// A/B frame-time comparison with uncertainty, effect size and stage attribution.
// Usage: node tools/axiom-dev/frame-compare.mjs --a a1/frames.csv [a2 ...] --b b1/frames.csv [b2 ...]
//   [--warmup-s 5] [--fps 144] [--threshold 0.05] [--resamples 1000] [--block 0] [--output report.json] [--require]
// Several files per side are passes; give them interleaved (A B A B) so peer builds hit both sides.
// Frames are autocorrelated (streaming bursts, shadow cascade refresh), so confidence intervals use a
// seeded moving-block bootstrap instead of the i.i.d. bootstrap, which would understate the spread.
// A regression needs both a CI that excludes zero and a relative change above --threshold.
import { readFileSync, writeFileSync } from 'node:fs';

const argv = process.argv.slice(2);
const flag = name => argv.includes(name);
const option = (name, fallback) => (flag(name) ? argv[argv.indexOf(name) + 1] : fallback);
const files = side => {
  const start = argv.indexOf(side);
  if (start < 0) return [];
  const out = [];
  for (let i = start + 1; i < argv.length && !argv[i].startsWith('--'); i++) out.push(argv[i]);
  return out;
};
const usage = 'Usage: frame-compare.mjs --a A.csv [...] --b B.csv [...] [--warmup-s 5] [--fps 144] [--threshold 0.05] [--output r.json] [--require]';
const warmupS = Number(option('--warmup-s', 5));
const fps = Number(option('--fps', 144));
const threshold = Number(option('--threshold', 0.05));
const resamples = Math.max(200, Number(option('--resamples', 1000)));
const [aFiles, bFiles] = [files('--a'), files('--b')];
if (!aFiles.length || !bFiles.length || ![warmupS, fps, threshold].every(Number.isFinite)) {
  console.error(usage);
  process.exit(2);
}

// --- input -------------------------------------------------------------------------------------
function load(path) {
  const [header, ...lines] = readFileSync(path, 'utf8').trim().split(/\r?\n/);
  const keys = header.split(',');
  const total = keys.indexOf('total_ms');
  if (total < 0 || !lines.length) throw Error(`${path}: no total_ms column or no frames`);
  const rows = lines.map(line => line.split(',').map(Number));
  // Warm-up: drop frames until warmupS of presented time has elapsed (loading spikes, first uploads).
  let elapsed = 0, skip = 0;
  while (skip < rows.length && elapsed < warmupS * 1000) elapsed += rows[skip++][total];
  const kept = rows.slice(skip);
  if (kept.length < 100) throw Error(`${path}: only ${kept.length} frames after ${warmupS}s warm-up`);
  const stages = keys.filter((k, i) => k.endsWith('_ms') && k !== 'total_ms' && kept.every(r => Number.isFinite(r[i])));
  const column = key => Float64Array.from(kept, r => r[keys.indexOf(key)]);
  return { path, frames: kept.length, skipped: skip, total: column('total_ms'), stages, column, has: key => keys.includes(key) };
}
const sideA = aFiles.map(load);
const sideB = bFiles.map(load);

// --- statistics --------------------------------------------------------------------------------
const sorted = xs => Float64Array.from(xs).sort();
const quantile = (s, q) => {
  const pos = (s.length - 1) * q, lo = Math.floor(pos), hi = Math.ceil(pos);
  return s[lo] + (s[hi] - s[lo]) * (pos - lo);
};
const concat = arrays => {
  const out = new Float64Array(arrays.reduce((n, a) => n + a.length, 0));
  let at = 0;
  for (const a of arrays) out.set(a, at), (at += a.length);
  return out;
};
// Deterministic PRNG (mulberry32) so the same inputs always print the same CI.
function rng(seed) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
// Resamples are histograms of 0.01 ms bins: O(frames + bins) per draw instead of a sort,
// so 1000 resamples of 100k-frame passes finish in about a second.
const BIN_MS = 0.01;
const blockLength = n => Math.max(8, Number(option('--block', 0)) || Math.round(Math.cbrt(n) * 2));
function binned(passes, bins) {
  return passes.map(p => Int32Array.from(p, x => Math.min(bins - 1, Math.round(x / BIN_MS))));
}
// Moving-block resample of every pass into one histogram; blocks keep hitch bursts together.
function drawHistogram(passes, hist, random) {
  hist.fill(0);
  let total = 0;
  for (const xs of passes) {
    const n = xs.length, block = blockLength(n);
    for (let filled = 0; filled < n; ) {
      const start = Math.floor(random() * (n - block + 1));
      const end = start + Math.min(block, n - filled);
      for (let i = start; i < end; i++) hist[xs[i]]++;
      filled += end - start;
    }
    total += n;
  }
  return total;
}
function histQuantiles(hist, total, qs) {
  const out = [], targets = qs.map(q => Math.min(total, Math.max(1, Math.ceil(q * total))));
  let seen = 0, k = 0;
  for (let bin = 0; bin < hist.length && k < targets.length; bin++) {
    seen += hist[bin];
    while (k < targets.length && seen >= targets[k]) out[k++] = Math.max(bin, 1) * BIN_MS;
  }
  return out;
}
// Bootstrap 95% CIs of the relative change stat(B)/stat(A) - 1 for each quantile, passes
// resampled independently per side.
function bootstrap(aPasses, bPasses, qs) {
  const random = rng(0x5eed);
  const max = Math.max(...aPasses.map(p => p.reduce((m, x) => Math.max(m, x), 0)), ...bPasses.map(p => p.reduce((m, x) => Math.max(m, x), 0)));
  // Frames over 2 s share the top bin; only a p99 beyond 2 s would be clamped.
  const bins = Math.min(Math.ceil(max / BIN_MS) + 2, 200_001);
  const [a, b] = [binned(aPasses, bins), binned(bPasses, bins)];
  const hist = new Uint32Array(bins);
  const deltas = qs.map(() => new Float64Array(resamples));
  for (let i = 0; i < resamples; i++) {
    const qa = histQuantiles(hist, drawHistogram(a, hist, random), qs);
    const qb = histQuantiles(hist, drawHistogram(b, hist, random), qs);
    qs.forEach((_, k) => (deltas[k][i] = qb[k] / qa[k] - 1));
  }
  return deltas.map(d => (d.sort(), [quantile(d, 0.025), quantile(d, 0.975)]));
}
// Vargha-Delaney A12 = P(frame from B slower than frame from A); 0.5 means no shift.
function a12(a, b) {
  const sa = sorted(a), sb = sorted(b);
  let greater = 0, ties = 0, i = 0;
  for (const x of sb) {
    while (i < sa.length && sa[i] < x) i++;
    let j = i;
    while (j < sa.length && sa[j] === x) j++;
    greater += i;
    ties += j - i;
  }
  return (greater + ties / 2) / (sa.length * sb.length);
}
const magnitude = a => {
  const d = Math.abs(a - 0.5) * 2; // |Cliff's delta|
  return d < 0.147 ? 'negligible' : d < 0.33 ? 'small' : d < 0.474 ? 'medium' : 'large';
};
// Longest run of consecutive frames over two budgets: one 300 ms freeze vs scattered single drops.
function hitches(xs, limit) {
  let count = 0, run = 0, longest = 0;
  for (const x of xs) {
    if (x > limit) count++, (run += 1), (longest = Math.max(longest, run));
    else run = 0;
  }
  return { over_two_budgets: count, longest_run: longest };
}

// --- comparison --------------------------------------------------------------------------------
const budget = 1000 / fps;
const allA = concat(sideA.map(p => p.total)), allB = concat(sideB.map(p => p.total));
const sA = sorted(allA), sB = sorted(allB);
const metrics = {};
const QUANTILES = [['p50', 0.5], ['p95', 0.95], ['p99', 0.99]];
const cis = bootstrap(sideA.map(p => p.total), sideB.map(p => p.total), QUANTILES.map(([, q]) => q));
for (const [index, [name, q]] of QUANTILES.entries()) {
  const a = quantile(sA, q), b = quantile(sB, q), ci = cis[index];
  const change = b / a - 1;
  const significant = ci[0] > 0 || ci[1] < 0;
  metrics[name] = {
    a_ms: +a.toFixed(3), b_ms: +b.toFixed(3), change: +change.toFixed(4),
    ci95: ci.map(x => +x.toFixed(4)), significant,
    verdict: !significant ? 'no detectable change' : Math.abs(change) < threshold ? 'real but under threshold'
      : change > 0 ? 'REGRESSION' : 'improvement',
  };
}
const effect = a12(allA, allB);

// Stage attribution: which frames.csv stage columns moved, at the median and in the slow tail.
// Tail = frames at or above each side's own p95 total, so a hitch source shows even when medians agree.
const shared = sideA[0].stages.filter(k => [...sideA, ...sideB].every(p => p.stages.includes(k)));
const tail = (side, s) => {
  const cut = quantile(s, 0.95);
  return key => concat(side.map(p => {
    const col = p.column(key);
    return col.filter((_, i) => p.total[i] >= cut);
  }));
};
const tailA = tail(sideA, sA), tailB = tail(sideB, sB);
const mean = xs => (xs.length ? xs.reduce((s, x) => s + x, 0) / xs.length : 0);
const stages = shared.map(key => {
  const a = sorted(concat(sideA.map(p => p.column(key)))), b = sorted(concat(sideB.map(p => p.column(key))));
  return {
    stage: key,
    median_a: +quantile(a, 0.5).toFixed(3), median_b: +quantile(b, 0.5).toFixed(3),
    median_delta: +(quantile(b, 0.5) - quantile(a, 0.5)).toFixed(3),
    tail_mean_a: +mean(tailA(key)).toFixed(3), tail_mean_b: +mean(tailB(key)).toFixed(3),
    tail_delta: +(mean(tailB(key)) - mean(tailA(key))).toFixed(3),
  };
}).sort((x, y) => Math.abs(y.median_delta) + Math.abs(y.tail_delta) - Math.abs(x.median_delta) - Math.abs(x.tail_delta));

// Shadow redraw causes (frames.csv shadow_cause, bits = render/shadow.rs CAUSE_*): how many
// frames each cause redrew, what those frames cost, and their share of the slow tail.
const CAUSES = ['force', 'mesh', 'coverage', 'uncovered', 'wind', 'refit'];
function shadowCauses(side, s) {
  if (!side.every(p => p.has('shadow_cause'))) return undefined;
  const cut = quantile(s, 0.95);
  const out = {};
  CAUSES.forEach((name, bit) => {
    let frames = 0, sum = 0, inTail = 0, tailFrames = 0, staged = 0;
    for (const p of side) {
      const cause = p.column('shadow_cause'), stagedCol = p.column('shadow_staged');
      p.total.forEach((t, i) => {
        if (t >= cut) tailFrames++;
        if (!(cause[i] & (1 << bit))) return;
        frames++, (sum += t);
        if (t >= cut) inTail++;
        if (stagedCol[i] >= 0) staged++;
      });
    }
    if (frames) out[name] = { frames, mean_total_ms: +(sum / frames).toFixed(2), tail_share: +(inTail / tailFrames).toFixed(3), with_staging: staged };
  });
  return out;
}

const report = {
  method: `moving-block bootstrap (${resamples} resamples, seeded), Vargha-Delaney A12, warm-up ${warmupS}s excluded`,
  target_fps: fps, threshold,
  a: sideA.map(p => ({ path: p.path, frames: p.frames, warmup_frames: p.skipped })),
  b: sideB.map(p => ({ path: p.path, frames: p.frames, warmup_frames: p.skipped })),
  total_ms: metrics,
  effect: { a12: +effect.toFixed(4), magnitude: magnitude(effect), meaning: 'P(B frame slower than A frame); 0.5 = no shift' },
  hitches: { a: hitches(allA, 2 * budget), b: hitches(allB, 2 * budget) },
  stages: stages.slice(0, 12),
  shadow_causes: { a: shadowCauses(sideA, sA), b: shadowCauses(sideB, sB) },
  regression: Object.values(metrics).some(m => m.verdict === 'REGRESSION'),
  caveat: sideA.length < 2 || sideB.length < 2
    ? 'Single pass per side: CI covers within-run noise only, not run-to-run or peer-build contention. Interleave >=2 passes per side.'
    : undefined,
};

if (flag('--output')) writeFileSync(option('--output'), JSON.stringify(report, null, 2) + '\n');
if (flag('--json')) console.log(JSON.stringify(report, null, 2));
else {
  const pct = x => `${x >= 0 ? '+' : ''}${(x * 100).toFixed(1)}%`;
  console.log(`frames A ${allA.length} (${sideA.length} pass) | B ${allB.length} (${sideB.length} pass) | warm-up ${warmupS}s cut`);
  for (const [name, m] of Object.entries(metrics))
    console.log(`${name.padEnd(4)} ${m.a_ms.toFixed(2)} -> ${m.b_ms.toFixed(2)} ms  ${pct(m.change).padStart(7)}  CI [${pct(m.ci95[0])}, ${pct(m.ci95[1])}]  ${m.verdict}`);
  console.log(`A12 ${report.effect.a12} (${report.effect.magnitude}) | hitches >${(2 * budget).toFixed(1)}ms A ${report.hitches.a.over_two_budgets} (run ${report.hitches.a.longest_run}) B ${report.hitches.b.over_two_budgets} (run ${report.hitches.b.longest_run})`);
  console.log('stage              median A->B (delta)        p95-tail mean A->B (delta)');
  for (const s of stages.slice(0, 8))
    console.log(`${s.stage.padEnd(18)} ${s.median_a.toFixed(2)}->${s.median_b.toFixed(2)} (${s.median_delta >= 0 ? '+' : ''}${s.median_delta.toFixed(2)})`.padEnd(46) +
      `${s.tail_mean_a.toFixed(2)}->${s.tail_mean_b.toFixed(2)} (${s.tail_delta >= 0 ? '+' : ''}${s.tail_delta.toFixed(2)})`);
  for (const side of ['a', 'b']) {
    const causes = report.shadow_causes[side];
    if (!causes) continue;
    console.log(`shadow causes ${side.toUpperCase()}: ` + (Object.entries(causes)
      .map(([n, c]) => `${n} ${c.frames}f ${c.mean_total_ms}ms tail ${(c.tail_share * 100).toFixed(0)}%`).join(' | ') || 'none'));
  }
  if (report.caveat) console.log(`note: ${report.caveat}`);
}
if (flag('--require') && report.regression) process.exitCode = 1;
