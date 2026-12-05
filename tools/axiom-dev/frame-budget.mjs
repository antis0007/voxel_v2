// Validate measured presentation cadence, never an average-FPS-only claim.
import { readFileSync, writeFileSync } from 'node:fs';

const args = process.argv.slice(2);
const option = name => args[args.indexOf(name) + 1];
const fps = Number(args.includes('--fps') ? option('--fps') : 144);
if (!args[0] || !Number.isFinite(fps) || fps <= 0) throw Error('Usage: frame-budget.mjs frames.csv --fps 144 [--output report.json] [--require]');
const [header, ...lines] = readFileSync(args[0], 'utf8').trim().split(/\r?\n/);
const keys = header.split(',');
const timeColumn = keys.indexOf('total_ms');
const frameColumn = keys.indexOf('frame');
if (timeColumn < 0 || frameColumn < 0 || !lines.length) throw Error('Missing measured frame timings');
const rows = lines.map(line => line.split(','));
const times = rows.map(row => Number(row[timeColumn]));
if (times.some(x => !Number.isFinite(x) || x <= 0)) throw Error('Invalid frame duration');
const contiguous = rows.every((row, index) => Number(row[frameColumn]) === index);
const ordered = [...times].sort((a, b) => a - b);
const percentile = fraction => ordered[Math.min(ordered.length - 1, Math.ceil(ordered.length * fraction) - 1)];
const duration = times.reduce((a, b) => a + b, 0);
const budget = 1000 / fps;
const stalls = times.filter(x => x > 2 * budget).length;
const p99 = percentile(0.99);
const report = {
  target_fps: fps, budget_ms: budget, frames: times.length, measured_seconds: duration / 1000,
  average_fps: times.length * 1000 / duration,
  frame_ms: { p50: percentile(0.5), p95: percentile(0.95), p99, max: ordered.at(-1) },
  over_budget_frames: times.filter(x => x > budget).length,
  stalls_over_two_budgets: stalls, contiguous_frame_indices: contiguous,
  acceptance: 'At least 60 measured seconds, contiguous samples, p99 within one frame budget, no frame over two budgets. Loading/warmup must already be excluded; screenshots must be disabled.',
  passed: duration >= 60000 && contiguous && p99 <= budget && stalls === 0,
};
const json = JSON.stringify(report, null, 2);
if (args.includes('--output')) writeFileSync(option('--output'), json + '\n');
console.log(json);
if (args.includes('--require') && !report.passed) process.exitCode = 1;
