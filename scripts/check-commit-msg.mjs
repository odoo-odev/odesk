// commit-msg hook: the first line follows the Odoo commit guideline used by the odev repositories,
// "[TAG] scope: what changed", e.g. "[IMP] ui: group conversations by folder".
import { readFileSync } from "node:fs";

const TAGS = ["ADD", "FIX", "IMP", "REF", "REM", "REV", "MOV", "REL", "I18N", "PERF", "CLN", "LINT", "MERGE"];
const subject = readFileSync(process.argv[2], "utf8").split("\n")[0].trim();
const pattern = new RegExp(`^\\[(${TAGS.join("|")})\\] [\\w*,./ -]+: \\S`);

// Git's own messages (merges, fixups, reverts) are left alone.
if (/^(Merge |fixup! |squash! |amend! |Revert ")/.test(subject) || pattern.test(subject)) process.exit(0);

console.error(`Commit message: "${subject}"
Expected "[TAG] scope: description", TAG among ${TAGS.join(", ")}.
Example: [IMP] ui: group conversations by folder`);
process.exit(1);
