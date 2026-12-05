import { prepareProposal } from "./agent-contract.mjs";
import { inspectBundle } from "./agent-bundles.mjs";
import { digest } from "./parity-snapshot.mjs";
import { history } from "./workspace.mjs";

// Recover the exact changed files from a publication. Current checkout files
// are only used as a source of bytes if their recorded hashes still match.
export function publicationPair(mission) {
  const before = new Map(), after = new Map();
  for (const step of mission.steps.filter(step => step.bundleId)) {
    const bundle = inspectBundle(step.bundleId);
    const { proposal, autoSources } = step.candidate ?? {};
    if (!proposal) throw new Error("Publication " + bundle.id + " has no archived edit proposal.");
    const originals = new Map(bundle.files.map(file => {
      const bytes = history(file.path, file.backupId);
      if (digest(bytes) !== file.before) throw new Error("Backup hash mismatch for " + file.path);
      return [file.path, { text: bytes.toString("utf8"), bytes, version: file.before }];
    }));
    const sources = [...(step.pins ?? []), ...(autoSources ?? [])]
      .filter(source => proposal.edits.some(edit => edit.source === source.id))
      .map(source => {
        const doc = originals.get(source.path);
        if (!doc || source.anchor?.version !== doc.version ||
            doc.text.slice(source.anchor.start, source.anchor.start + source.text.length) !== source.text) {
          throw new Error("Archived edit anchor does not match the original for " + source.path);
        }
        return { ...source, doc, original: doc.text, start: source.anchor.start };
      });
    const candidates = new Map(prepareProposal(proposal, sources).map(edit => [edit.doc, Buffer.from(edit.text)]));
    for (const file of bundle.files) {
      const original = originals.get(file.path);
      const candidate = candidates.get(original);
      if (!candidate || digest(candidate) !== file.after) throw new Error("Published hash mismatch for " + file.path);
      if (after.has(file.path) && digest(after.get(file.path)) !== file.before) {
        throw new Error("Publication bundles are not consecutive for " + file.path);
      }
      if (!before.has(file.path)) before.set(file.path, original.bytes);
      after.set(file.path, candidate);
    }
  }
  if (!before.size) throw new Error("No publication files recorded.");
  return { before, after };
}
