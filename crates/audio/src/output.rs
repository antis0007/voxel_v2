//! WinMM owns only stable boxed buffers on this worker thread. Headers are
//! unprepared before memory is accessed again; reset returns queued blocks on exit.
use super::*;
use std::{
    ffi::{c_char, c_void},
    mem::size_of,
    ptr, thread,
    time::Duration,
};
#[repr(C, packed(1))]
struct Format {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes_sec: u32,
    align: u16,
    bits: u16,
    extra: u16,
}
#[repr(C)]
struct Header {
    data: *mut c_char,
    len: u32,
    recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: *mut Header,
    reserved: usize,
}
#[link(name = "winmm")]
unsafe extern "system" {
    fn waveOutOpen(
        handle: *mut *mut c_void,
        id: u32,
        format: *const Format,
        callback: usize,
        instance: usize,
        flags: u32,
    ) -> u32;
    fn waveOutPrepareHeader(handle: *mut c_void, header: *mut Header, size: u32) -> u32;
    fn waveOutUnprepareHeader(handle: *mut c_void, header: *mut Header, size: u32) -> u32;
    fn waveOutWrite(handle: *mut c_void, header: *mut Header, size: u32) -> u32;
    fn waveOutReset(handle: *mut c_void) -> u32;
    fn waveOutClose(handle: *mut c_void) -> u32;
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut c_void;
    fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
}
/// The mixer sleeps between short bursts, so the top priority cannot starve
/// other threads; at HIGHEST it still missed its deadline during the startup
/// burst of horizon and shader work.
const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;
/// Queued output blocks of 512 frames; five hold about 53 ms at 48 kHz.
const BUFFERS: usize = 5;

/// Holds the 1 ms system timer for the mixer's lifetime. Without it the 2 ms
/// sleep rounds up to the 15.6 ms default tick, leaving the queued blocks a
/// few milliseconds from an underrun whenever the game loads every core;
/// underruns are heard as crackle.
struct TimerPeriod;
impl TimerPeriod {
    fn begin() -> Self {
        unsafe {
            timeBeginPeriod(1);
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        }
        Self
    }
}
impl Drop for TimerPeriod {
    fn drop(&mut self) {
        unsafe {
            timeEndPeriod(1);
        }
    }
}
struct Buffer {
    data: Box<[i16; 1024]>,
    header: Box<Header>,
    prepared: bool,
}
impl Buffer {
    fn new() -> Self {
        let mut data = Box::new([0; 1024]);
        let header = Box::new(Header {
            data: data.as_mut_ptr().cast(),
            len: 2048,
            recorded: 0,
            user: 0,
            flags: 0,
            loops: 0,
            next: ptr::null_mut(),
            reserved: 0,
        });
        Self {
            data,
            header,
            prepared: false,
        }
    }
}

pub(super) fn run(
    rx: mpsc::Receiver<Play>,
    layer_rx: mpsc::Receiver<layers::Command>,
    running: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
) {
    let _timer = TimerPeriod::begin();
    let mut layers = layers::Layers::new(synth::RATE);
    while running.load(Ordering::Relaxed) {
        let format = Format {
            tag: 1,
            channels: 2,
            rate: synth::RATE,
            bytes_sec: synth::RATE * 4,
            align: 4,
            bits: 16,
            extra: 0,
        };
        let mut device = ptr::null_mut();
        // WAVE_MAPPER, CALLBACK_NULL: no foreign callback or cross-thread pointer.
        if unsafe { waveOutOpen(&mut device, u32::MAX, &format, 0, 0, 0) } != 0 {
            STATUS.store(2, Ordering::Relaxed);
            for _ in 0..100 {
                while rx.try_recv().is_ok() {}
                layers.receive(&layer_rx);
                if !running.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            continue;
        }
        STATUS.store(1, Ordering::Relaxed);
        let mut buffers: Vec<_> = (0..BUFFERS).map(|_| Buffer::new()).collect();
        let mut mixer = mixer::Mixer::new();
        let mut started = false;
        let mut slept = std::time::Instant::now();
        let mut failed = false;
        while running.load(Ordering::Relaxed) && !failed {
            let enabled = active.load(Ordering::Relaxed);
            layers.begin(enabled);
            layers.receive(&layer_rx);
            mixer.admit(&rx, enabled);
            let woke = std::time::Instant::now();
            let mut refilled = 0;
            for buffer in &mut buffers {
                if buffer.prepared {
                    let result = unsafe {
                        waveOutUnprepareHeader(
                            device,
                            &mut *buffer.header,
                            size_of::<Header>() as u32,
                        )
                    };
                    if result == 33 {
                        continue;
                    } // WAVERR_STILLPLAYING; buffer remains device-owned.
                    if result != 0 {
                        failed = true;
                        break;
                    }
                    buffer.prepared = false;
                }
                mixer.fill(&mut buffer.data[..], enabled, &mut layers);
                buffer.header.flags = 0;
                if unsafe {
                    waveOutPrepareHeader(device, &mut *buffer.header, size_of::<Header>() as u32)
                } != 0
                {
                    failed = true;
                    break;
                }
                buffer.prepared = true;
                refilled += 1;
                if unsafe { waveOutWrite(device, &mut *buffer.header, size_of::<Header>() as u32) }
                    != 0
                {
                    failed = true;
                    break;
                }
            }
            // Every block came back finished: the device drained the queue
            // before this pass, which is heard as a gap.
            if started && refilled == BUFFERS {
                UNDERRUNS.fetch_add(1, Ordering::Relaxed);
            }
            if started {
                let gap = woke.duration_since(slept).as_micros() as u32;
                let mix = woke.elapsed().as_micros() as u32;
                LONGEST_GAP_US.fetch_max(gap, Ordering::Relaxed);
                LONGEST_MIX_US.fetch_max(mix, Ordering::Relaxed);
            }
            started = true;
            slept = std::time::Instant::now();
            thread::sleep(Duration::from_millis(2));
        }
        mixer.flush();
        // A driver failure must never free memory it might still own.
        if unsafe { waveOutReset(device) } == 0 {
            for mut buffer in buffers {
                if buffer.prepared
                    && unsafe {
                        waveOutUnprepareHeader(
                            device,
                            &mut *buffer.header,
                            size_of::<Header>() as u32,
                        )
                    } != 0
                {
                    std::mem::forget(buffer);
                }
            }
            unsafe {
                waveOutClose(device);
            }
        } else {
            std::mem::forget(buffers);
        }
        STATUS.store(2, Ordering::Relaxed);
        for _ in 0..50 {
            if !running.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}
