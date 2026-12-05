//! Queue each interval once. The writer owns all filesystem checks.
pub(crate) fn needed(last: Option<usize>, shot: usize) -> bool {
    last != Some(shot)
}
#[cfg(test)]
mod tests {
    use super::needed;
    #[test]
    fn one_request_per_shot_across_frames() {
        let mut last = None;
        let mut requests = 0;
        for shot in (0..3).flat_map(|shot|std::iter::repeat_n(shot,1500)) {
            if needed(last, shot) {
                last = Some(shot);
                requests += 1;
            }
        }
        assert_eq!(requests, 3);
    }
}
