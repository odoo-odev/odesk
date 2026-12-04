# Odesk

Anciennement « Odev Desk » : les installations existantes passent à Odesk par un simple
`dnf upgrade` / `apt upgrade` (paquet `odesk`, la commande `odev-desk` lance toujours l'app),
réglages et préférences conservés.

Application desktop (Tauri 2, macOS + Linux) qui pilote `odev ai` pour les BA / Sales :
conversations Claude listées depuis `~/.claude/projects`, terminal intégré qui lance
`odev ai` (donc le sandbox bwrap / seatbelt d'odev), dossiers ajoutés par conversation,
skills (activation + PR distante), édition d'`odev.cfg` et du `CLAUDE.md` principal avec historique.

## Installer

Fedora : avec `dnf`, pas `rpm -i`, qui n'installe pas les dépendances (WebKitGTK :
`libwebkit2gtk-4.1.so.0 is needed by odesk`) et ne connaît pas la clé de signature (`NOKEY`).
Le dépôt donne aussi les mises à jour :

    sudo tee /etc/yum.repos.d/soez-packages.repo <<'EOF'
    [soez-packages]
    name=SoEz Packages Repository
    baseurl=https://packages.soez.be/fedora/
    enabled=1
    gpgcheck=1
    gpgkey=https://packages.soez.be/RPM-GPG-KEY-soez
    EOF
    sudo dnf install odesk

ou, pour un .rpm téléchargé : `sudo rpm --import https://packages.soez.be/RPM-GPG-KEY-soez`
puis `sudo dnf install ./odesk-*.rpm`.

WSL (WSLg) : l'échelle d'affichage de Windows est reprise au lancement (`GDK_SCALE`, entier :
150 % et plus donnent 2). Pour une autre taille, lancer `GDK_SCALE=1 odesk` (ou 2, 3).

## Développer

### Prérequis

- odev installé et dans le PATH du shell de connexion
- Rust : `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- Node ≥ 18
- Linux (Fedora) : `sudo dnf install webkit2gtk4.1-devel libsoup3-devel openssl-devel librsvg2-devel`
- Linux (Debian/Ubuntu) : `sudo apt install libwebkit2gtk-4.1-dev libsoup-3.0-dev libssl-dev librsvg2-dev`
- macOS : Xcode Command Line Tools
- `gh auth login` pour proposer des modifications de skills

### Lancer

    npm install
    npm run dev       # fenêtre de dev
    npm run build     # .deb / .AppImage (Linux), .dmg (macOS)

En CI (`.forgejo/workflows/build.yml`), chaque push sur `main` publie le .rpm / .deb sur
packages.soez.be et construit un .dmg universel (artefact `odesk-macos`) sur un runner
macOS (label `macos`). Le .dmg n'est signé qu'ad hoc, sans notarisation : au premier lancement,
clic droit → Ouvrir, ou `xattr -dr com.apple.quarantine "/Applications/Odesk.app"`.

## Fichiers utilisés

| Quoi                      | Où                                                                                                                              |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| Conversations             | `~/.claude/projects/*/*.jsonl` (lecture seule)                                                                                  |
| Réglages par conversation | `~/.config/odev-desk/conversations.json`                                                                                        |
| Profils par dossiers      | `~/.config/odev-desk/profiles.json`                                                                                             |
| Historique de CLAUDE.md   | `~/.config/odev-desk/claude-md-history/`                                                                                        |
| Config odev               | `~/.config/odev/odev.cfg` (copie `odev.cfg.odev-desk.bak` au premier enregistrement)                                            |
| Skills                    | `<paths.repositories>/<dépôt>/skills/*/SKILL.md`, dépôts lus dans `[skills] repositories` (défaut : ps-ai-skills, bs-ai-skills) |
