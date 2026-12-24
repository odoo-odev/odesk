# Source control

[← Odesk](../../README.md)

- **Changes**: a button per file deletes a new file or discards its changes, after confirmation; diff, commit, push.
- **Pull**: **⤓ Pull** appears when there are commits to fetch, fast-forward only (nothing is merged by itself).
- **Write with AI**: the commit message, or a pull request's title and description, from the changes themselves. Claude
  only answers: it can run no command and change no file while writing them. The other assistants cannot be held to that,
  so the button is for Claude only.
- **Pull request**: the **Pull request** tab lists its **checks** (GitHub with `gh pr checks`, Forgejo with `tea`): failed first, then running and
  passed, with their duration; a click opens the job's log. Followed every 15 seconds while one is running. On Forgejo,
  the tab shows the PR too.
- **Branches**: a click on the branch's name switches to another (local branches or ones only on GitHub); uncommitted
  changes follow, after confirmation.
- **Worktrees**: Push and source control follow the one the AI is working in now; those with commits to push stay in the
  list. **Clean up…** removes, after confirmation, the copies that lose nothing (no changes and already pushed, or whose
  folder is gone), never odev's worktrees nor those used in the last 24 h.
- Git hooks, and the Odoo version (read from the `__manifest__.py` files) in the status bar.
- **In the list**, a folder's header shows where the project stands; a conversation shows the branch it worked on
  (Claude and Copilot), greyed once the folder has left it, and its **pull request** (`#123`, coloured by open / draft /
  merged / closed, click to open it) with the state of its checks (✓ passed, ✗ failed, ● running, details on hover).
  Your GitHub PRs are read with `gh`, those of a Forgejo / Gitea repository with `tea` (only the `tea` account of the
  repository's server); every 5 minutes per repository, every 30 seconds while checks are running (Settings → Conversations
  to turn it off).
- **When a commit, a pull or a push fails**, **Ask the AI to fix it** hands the error to the open conversation (if it
  works in that repository): the output is saved in `.git/odesk/` (never committed) and the AI reads it and fixes the
  cause. It makes the commit again but does not push (it cannot from its sandbox): you push again from Odesk.

**Git, confined**: git runs outside odev's sandbox, in folders the agent can change, so Odesk confines it in turn.

- Odesk refuses a repository whose local configuration runs a command (`filter.*`, `core.sshCommand`…, except git-lfs's
  filter); the panel says which setting and what to do.
- Reads (status, diff, history) and the commit, hooks included, run in bwrap (Linux) or sandbox-exec (macOS): they see
  the repository, the system and the tools on the PATH, but not the rest of the home folder (keys, tokens, Odesk's
  settings), and only write to the repository and pre-commit's cache.
- On Linux, the hooks reach only the sites tools are downloaded from (GitHub, PyPI, npm, crates.io…) and your **Allowed
  sites**, over https, and nothing of your computer (databases, Docker). A refused site is named in the commit's output.
  On macOS they keep the network.
- Fetch, pull and push need your credentials, so they run outside, without hooks. The `pre-push` hook is run before, in
  the sandbox, and a failure cancels the push. They leave the submodules alone (update those in a terminal), and Odesk
  refuses to contact the server of a repository whose own configuration sets a proxy (`http.proxy`…) or turns certificate
  checks off: put your proxy in your own git settings.
- A GPG-signed commit does not work from Odesk, because `~/.gnupg` stays hidden: make that commit in a terminal.
