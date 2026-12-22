# Odesk

![lines of code](docs/badges/loc.svg) ![rust](docs/badges/rust.svg) ![front-end](docs/badges/frontend.svg)
![polyscan](docs/badges/polyscan.svg) ![max complexity](docs/badges/complexity.svg)
![tauri](docs/badges/tauri.svg) ![rust edition](docs/badges/edition.svg) ![xterm.js](docs/badges/xterm.svg)
![version](docs/badges/version.svg)

Application desktop (Tauri 2, macOS + Linux) qui pilote `odev ai` pour les BA / Sales.

![Odesk : onglets par espace, terminal, contrôle de source et sortie](docs/screenshot.png)

## Fonctionnalités

- **Conversations** Claude, Copilot, Antigravity et OpenCode listées depuis leurs dossiers locaux, avec des onglets
  groupés par espace ou par dossier, style cerné ou raccordé comme Chrome (Réglages → Interface) (l'icône de l'IA respire quand le terminal travaille) ; un groupe replié montre son nombre d'onglets dans une pastille.
  **Supprimer** (clic droit ou ⋮ sur une conversation) la retire de la liste, après confirmation, quelle que soit son
  IA ; « Annuler » la fait revenir. Ses fichiers restent où l'IA les a écrits.
  La barre d'état indique la dernière activité de la conversation ouverte (« il y a 5 min », date exacte au survol).
  À côté du dossier, un bouton au nom du programme qui l'a démarrée (`odev ai`, `sarang`…) montre la commande complète
  comme dans un terminal (`cd` dans le dossier, puis une option par ligne), avec « Copier » pour la coller telle quelle. Pendant la vérification des dossiers, avant le démarrage, le terminal le dit.
  Une nouvelle conversation démarre avec l'IA choisie pour son dossier (Réglages du projet), sinon celle de son espace,
  sinon la dernière lancée dans son espace : Antigravity pour un espace perso, Claude pour le travail, par exemple.
  **Palette** (Ctrl+P, Ctrl+Shift+P dans le terminal) : onglets, conversations, dossiers (« Nouvelle conversation dans … »,
  avec l'IA du projet ou celle de l'espace ; aussi via `+` ou Maj+Entrée sur un onglet ou une conversation) et commandes
  en une recherche approximative comme dans VS Code (`lvpl` trouve « Leave Plan », mots dans n'importe quel ordre, sans accents) ;
  `>` au début pour les commandes seules ; ce qui est choisi souvent et récemment remonte.
  **Taille de l'interface** (Réglages → Interface, de 90 à 160 %) : agrandit toute la fenêtre, conversation comprise ;
  la taille du texte de la conversation seule se règle à part (Réglages → Terminal, ou Ctrl+= / Ctrl+-).
  **Liste masquée** (Ctrl+B) : une poignée reste au bord gauche ; la pointer (ou cliquer dessus) fait glisser la liste
  par-dessus le terminal, le temps de changer de conversation (désactivable au survol dans Réglages → Interface → Ouvrir
  la liste au survol).
- **Nouvelle conversation** : le message d'abord (le curseur y attend), puis une ligne de pastilles pour le dossier, les
  autres dossiers et la base ; chacune ouvre son panneau en dessous. Le dossier propose les derniers utilisés et ceux
  des espaces (sans `*`), même avant leur première conversation. Ctrl+Entrée démarre de n'importe où (le
  raccourci est écrit sur Démarrer), avec « Le saviez-vous ? » en dessous.
- **Conversations en chat** (expérimental, Réglages → Interface) : une conversation Claude s'affiche comme un chat au
  lieu d'un terminal, toujours dans la sandbox d'odev (`odev ai --structured`, avec un odev-plugin-ai qui le connaît).
  Échap arrête la réponse en cours, comme dans Claude ou ChatGPT.
  Ce que fait l'assistant se replie en « N étapes » sous sa réponse, chaque étape avec ce qu'elle a donné (une
  modification de fichier : les lignes retirées en rouge, ajoutées en vert, « +3 −1 » dans son titre ; un sous-agent :
  carte dépliable avec sa consigne, ses étapes imbriquées et sa réponse en markdown), aussi dans une
  conversation reprise ; un diff dans une réponse est coloré de la même façon. Quand l'assistant n'est plus connecté (connexion
  expirée), une carte le dit : **Se reconnecter** ouvre sa connexion dans un terminal de cet ordinateur (hors sandbox),
  puis **Relancer**. Un lien vers un fichier
  dans une réponse l'ouvre comme depuis le panneau Fichiers (une image dans Odesk), seulement dans les dossiers de la
  conversation. Au démarrage, une carte liste les étapes (vérification des dossiers,
  espace de travail, démarrage de l'assistant), coche chacune, remplit une barre et compte les secondes, puis dit
  quand vous pouvez écrire ; ses demandes d'autorisation (commande, fichier,
  site hors de la liste de l'espace) attendent sur une ligne en haut du champ de saisie, avec Autoriser / Refuser (et
  Toujours autoriser / Toujours bloquer pour les sites ; Passer en auto si le mode auto est autorisé) ; les
  sites contactés ou bloqués et les services qu'il lance (`localhost:…`, à ouvrir d'un clic) apparaissent dans le fil.
  Réponses en markdown. Une conversation reprise affiche ses échanges précédents (lus dans son historique local) dès le clic, pendant la vérification des dossiers et le démarrage. Une conversation Claude déjà ouverte dans une autre fenêtre (un terminal, une autre app) n'est pas relancée une seconde fois : elle est suivie en direct, en lecture, et « Continuer ici » apparaît une fois fermée là-bas. Une
  image collée part avec le message ; un fichier collé (copié dans le gestionnaire de fichiers) ou glissé est copié
  dans le dossier de la conversation et attend en pastille dans le champ de saisie, jusqu'à l'envoi. Les messages plus
  anciens d'une longue conversation se chargent en remontant. L'interrupteur n'est proposé qu'avec un plugin qui
  connaît `--structured`. Avec un plugin plus récent, Copilot, OpenCode et Antigravity s'affichent aussi en chat
  (protocole ACP : mêmes étapes et mêmes demandes d'autorisation, modèle au choix, historique repris par l'agent
  lui-même). Avec un plugin qui le permet, l'analyse d'une tâche et l'écriture d'un module (« Vers Odesk » compris)
  s'ouvrent aussi en chat : le premier message est celui qu'odev compose (ses consignes et le fichier où il a rangé la
  tâche, que l'IA lit comme un document et non comme vos instructions) ; sinon elles restent dans un terminal. Un espace qui démarre avec Sarang
  (sa propre commande, Réglages → Avancé) s'affiche aussi en chat, pour Claude, Antigravity et Copilot. Un bloc de commande a ses boutons Copier et
  Exécuter dans un terminal (demandé d'abord, comme depuis le terminal ; aussi au clic droit sur un texte choisi).
  Réglages → Chat : police, taille, interligne et largeur du texte, et la réflexion du modèle (un résumé de ce qu'il a
  pensé avant de répondre, replié au-dessus de la réponse, affiché ou masqué).
  Les extensions de Claude Code (les « mods » installés, comme un suivi de tâche Odoo) s'affichent aussi en chat : leurs
  panneaux à droite de la conversation, un onglet chacun (× pour le fermer ; leur bord gauche se tire pour les élargir, double-clic
  pour la largeur par défaut), leur ligne au-dessus de la zone de saisie,
  leurs messages et leur ligne d'état ; boutons, liens, champs et listes y répondent comme dans l'app de Claude (la touche affichée sur un bouton l'actionne
  après un clic dans le panneau). Odesk
  n'exécute aucun code d'une extension dans sa fenêtre : il dessine ce qu'elle décrit et lui transmet vos clics.
  Sous la zone de saisie : le trombone ajoute un fichier ou une image, taper `/` ouvre le menu des commandes (dont `/usage` en carte au-dessus du champ, ainsi que les commandes et skills annoncés par l'agent ; les réponses d'info s'affichent, mises en forme, dans une carte fermable sans polluer le fil ; `/context` et `/usage` répondent tout de suite, même pendant que l'assistant travaille), la pastille du modèle le change en cours de
  conversation, celle de la réflexion règle le temps que le modèle prend pour répondre (Claude et Copilot), et celle du mode bascule entre Demander, Édition auto, Plan et Auto (Maj+Tab dans la zone de message passe au suivant, comme dans Claude Code). Envoyer un message pendant que l'assistant travaille l'empile en file au-dessus de la zone (envoyé automatiquement ensuite, ou tout de suite avec **Envoyer maintenant**). Quand l'assistant pose des questions à choix multiples (Claude ou ACP), une carte interactive au-dessus de la zone de saisie permet de cliquer ses choix (ou d'écrire dans « Autre… ») et d'envoyer les réponses en un clic. Le dossier
  où travaille l'assistant est rappelé dessous ; un clic montre les dossiers qu'il voit.
- **Serveur d'IA** (Réglages → Avancé) : Claude utilise les serveurs d'Anthropic ; pour en utiliser un autre (celui
  d'Odoo par exemple), choisir le fichier de réglages Claude fourni par l'équipe. Odesk l'écrit dans la config d'odev
  (`ai.claude_settings`, que `odev ai` passe à Claude par `--settings`) et affiche le serveur utilisé, jamais le jeton.
  Proposé avec un plugin qui connaît `--settings`.
- **Dossiers & Google Drive** : le dossier d'une conversation (un par client ou sujet) regroupe ses fichiers, consignes
  et mémoire, avec un panneau **Fichiers** à côté de la conversation : ses dossiers en arbre, dépliés sur place
  (son dossier de travail d'abord, puis ceux ajoutés et ceux du projet ; le **+** au-dessus en ajoute ou en retire),
  les fichiers ajoutés allant dans le dossier sélectionné ; glisser-déposer, icônes en
  couleur par type de fichier, clic pour ouvrir : aperçu des images dans Odesk, les autres fichiers dans leur
  application habituelle, sauf ceux qui pourraient lancer un programme (script, raccourci, installeur, page web), montrés
  dans leur dossier ; clic droit ou bouton ⋮ pour le menu). Un dossier peut être lié à un dossier **Google Drive** (en collant son lien ou en
  parcourant Mon Drive / Drives partagés / Partagés avec moi) pour récupérer, envoyer ou synchroniser ses fichiers
  explicitement depuis le panneau Fichiers (nécessite `rclone`, configurable dans Réglages → Interface). Avant un
  envoi (Push), Odesk vérifie que personne n'a modifié les fichiers sur Google Drive depuis la dernière
  synchronisation : ceux qui l'ont été sont listés et laissés tels quels au lieu d'être écrasés.
- **Espaces** (Réglages → Espaces, ou « Nouvel espace… » dans le menu des espaces) : un espace regroupe les conversations de
  certains dossiers (travail, perso, un client…). Une conversation va d'elle-même dans l'espace de son dossier (le
  dossier le plus précis l'emporte) et en prend la couleur, la section dans la liste et les réglages : IA de départ,
  autres dossiers ouverts à ses conversations, mode yolo ; la commande, le navigateur, le prompt de commit et les
  motifs sont sous « Avancé ». L'espace affiché se choisit sur la barre juste au-dessus de la liste (ou Ctrl+1 pour Tous,
  Ctrl+2 pour le premier espace…) ; le bouton au bout de cette barre règle l'affichage : grouper par dossier,
  date ou IA, l'ordre, seulement les conversations ouvertes, déplier ou replier d'un niveau ; il porte un point quand la
  liste n'est pas affichée comme d'habitude. Avec « Tous », la liste fonctionne en accordéon : ouvrir un espace replie les autres, et les espaces repliés restent visibles en haut et en bas de la liste pendant que seul l'espace ouvert défile (Réglages → Interface → « Un seul espace ouvert à la fois » pour en garder plusieurs ouverts). La loupe en haut (ou Ctrl+K) ouvre la recherche ; Échap la referme. En bas de la liste : « Réglages et aide » (Réglages, nouvelle fenêtre, raccourcis, nouveautés) et la part de votre abonnement déjà utilisée par l'assistant de la conversation ouverte : session de 5 heures et semaine pour Claude et Antigravity (pour la famille du modèle choisi), mois pour Copilot (demandé à GitHub), plus la semaine propre à un modèle quand Claude en compte une (Fable), et une barre « Contexte » pour la conversation ouverte en chat (ce que l'assistant garde encore en tête, à jour après chaque réponse ; un clic dessus en montre le détail, comme `/context`) ; au survol, quand elle repart ; un clic en ouvre le détail ; Réglages → Interface pour la masquer. Le « ⋯ » en haut à droite regroupe ce qui touche la conversation ouverte. Clic droit sur un
  dossier ou une conversation → **Ranger dans l'espace** : le dossier (et tout ce qu'il contient) y passe, ou dans un
  nouvel espace. Sans « Travail Odoo », Nouvelle conversation ne propose pas de base. Clic droit sur un espace du menu :
  n'afficher que lui, l'ouvrir dans une fenêtre, modifier les espaces. Les anciens groupes deviennent des espaces au
  premier lancement, avec leurs dossiers, leur couleur et leurs réglages.
- **Raccourcis clavier à votre main** : Réglages → Raccourcis clavier (ou F1) liste les raccourcis ; **Modifier** à côté
  de l'un d'eux attend les nouvelles touches (Ctrl ou Alt avec une touche, ou F1 à F12 ; Échap annule), **Par défaut**
  le remet, et les menus affichent les touches choisies. Échap reste réservé à fermer une fenêtre et à arrêter une
  réponse ; sur macOS, il ne fait plus sortir la fenêtre du plein écran.
- **Autres façons de démarrer** dans la flèche ▾ à côté de `+` (ou de « + Nouvelle conversation ») : analyser une tâche,
  écrire le module, remplir une base de démo ; l'assistant s'ouvre directement sur ce choix, `+` seul ouvre une conversation.
  Quand `odev-plugin-hosted` est installé, **Depuis une URL Odoo…** vérifie l'adresse d'une base (`odev info`), sélectionne
  son dépôt s'il est déjà cloné, ou le clone (`odev clone`) avant de démarrer.
- **Tâches Odoo en un clic** (désactivé par défaut ; s'active dans un terminal avec `odesk --bookmarklet on`, se
  coupe avec `off`, `status` dit où il en est) : réglages > Interface > Outils Odoo > « Ajouter à mon navigateur… »
  ouvre une page qui montre comment glisser le bouton « Vers Odesk » dans la barre de favoris. Sur une tâche Odoo, ce
  bouton copie la tâche (titre, description, lien) et ouvre Odesk (lien `odesk://task`, sans contenu) : un bandeau
  propose d'analyser la tâche ou d'écrire le module, avec le numéro de la tâche déjà rempli. Quand la tâche indique la
  base du client (champ `saas_database_url` d'odoo.com), le bouton la lit aussi : l'assistant ouvre « Depuis une URL
  Odoo… » avec cette base remplie et la vérifie aussitôt (avec la tâche pour motif) pour trouver son dépôt, à cloner s'il
  ne l'est pas encore. Sur une sous-tâche, c'est
  bien elle qui est prise, pas sa tâche mère. Le texte caché de la description (invisible à l'écran : blanc sur blanc,
  taille nulle…), qui pourrait donner des ordres à l'IA, n'est pas copié, et le bouton le signale. La première fois, le
  navigateur demande d'ouvrir Odesk. Désactivé, le réglage n'apparaît pas et le lien `odesk://task` est ignoré. Linux
  seulement pour l'instant.
- **Une seule fenêtre** : lancer Odesk alors qu'il est déjà ouvert ramène sa fenêtre au lieu d'en ouvrir une seconde.
- **Écrire un module : le plan d'abord** : avec Claude Code, l'assistant « Écrire le module » propose (coché par défaut)
  de montrer le plan du module avant de l'écrire (`odev scaffold --plan`) : l'IA explore, présente ce qu'elle compte
  construire, et n'écrit rien avant votre accord. Une tâche copiée depuis le navigateur est écrite par d'autres : odev la
  donne à l'IA comme un fichier à lire, pas comme vos instructions, et pendant ces sessions GitHub est en lecture seule et
  chaque commande demande votre accord.
- **Vidéo de démo** (flèche ▾ à côté de `+` → Vidéo de démo ; désactivable dans Réglages → Interface → Outils Odoo) :
  décrire la démo avec ses mots (titre, public, applications et produits, ce qu'il faut montrer, langue, voix,
  fichiers voulus). L'IA prépare une base Odoo avec des données crédibles, écrit un scénario modifiable
  (`demo/demo.yaml`), le vérifie puis enregistre la vidéo : curseur visible, éléments mis en évidence, écrans de titre
  et de résumé, voix off et sous-titres. Fichiers dans `demo/out/` : vidéo sous-titrée, vidéo sans sous-titres,
  sous-titres `.srt`, voix seule `.wav`, au choix ; on demande ensuite des changements en langage courant (« plus
  lent », « en anglais », « sans sous-titres ») et elle refait la vidéo. **Voix naturelle** (Piper, hors ligne) : à
  télécharger une fois par langue, français ou anglais (~90 Mo, chaque fichier vérifié), depuis Réglages → Interface →
  Outils Odoo ou depuis le formulaire ; sans elle, voix robotique (espeak-ng, ou celle de macOS), sinon sous-titres
  seuls. Nécessite `ffmpeg`. Le panneau Fichiers reconnaît vidéos, sons et sous-titres.
- **Terminal intégré** qui lance `odev ai`, donc le sandbox bwrap / seatbelt d'odev ; dossiers ajoutés par conversation (le **+** du panneau Fichiers : le dossier principal, verrouillé, puis ceux ajoutés ; un clic droit ou le **⋯** d'un dossier ajouté le retire, ou ouvre la page de son dépôt (GitHub, Forgejo…) ; le bouton **Dossiers** en donne le nombre) ; une nouvelle conversation, l'analyse et le scaffold d'une tâche acceptent des documents (PDF,
  captures…), copiés hors du dossier de travail (pas de risque de les commiter) et ouverts à l'agent (`-d`), gardés avec
  la conversation (une relance les rouvre) et supprimés après 30 jours sans usage. Une description copiée depuis Odoo est signalée dans l'assistant, avec le n° de la tâche quand le
  navigateur le donne (Chrome), et odev la lit sans appui sur Entrée.
  Une image copiée se colle dans le terminal (Ctrl+V ou clic droit → Coller) : une capture, et aussi une image
  copiée dans Fichiers ou la visionneuse d'images, que l'agent reçoit comme image et non comme un chemin qu'il ne
  peut pas ouvrir (Linux). L'IA ne lit jamais le presse-papiers elle-même : Odesk lui passe l'image que vous collez, et
  rien d'autre (il faut un odev-plugin-ai qui connaît `--clipboard`).
  Les liens (Ctrl+clic dans le terminal, services en écoute) s'ouvrent dans le navigateur choisi (Réglages →
  Interface, ou par espace) ; ceux vers cet ordinateur (`localhost`, un Odoo lancé par l'IA…) peuvent aller dans un
  autre, **Navigateur des liens de test** (un Chromium pour les tests, Chrome pour le reste).
  La pastille des services en bas de la fenêtre liste les serveurs lancés dans toutes les conversations ouvertes
  (un Odoo démarré dans l'une reste visible depuis les autres), chacun avec son icône et le nom de sa
  conversation (ou du terminal du panneau du bas où il tourne) : un clic sur ce nom y emmène.
  Clic droit sur un lien du terminal : l'ouvrir dans le navigateur habituel ou dans celui de test (celui de test en
  premier pour `localhost`), ou le copier.
  Clic droit sur un texte sélectionné → **Exécuter dans un terminal** : après confirmation (la commande est montrée en
  entier, Entrée confirme), elle tourne dans le terminal du panneau du bas déjà ouvert dans ce dossier s'il attend
  une commande, sinon dans un nouveau, sur l'ordinateur et avec les droits de l'utilisateur, hors du sandbox de la
  conversation (un `git push` que l'agent ne peut pas faire, par exemple).
  Un terminal du panneau du bas (Ctrl+Alt+T, le « + » du panneau, Exécuter dans un terminal) s'ouvre dans le dossier
  de la conversation ouverte, en chat aussi. Fermer un terminal arrête tout ce qui y tourne (demandé d'abord si une
  commande est en cours). En bas de la fenêtre, **⌨ N terminaux · N en cours** compte les terminaux ouverts, même
  panneau masqué ; un clic les affiche.
- **Contrôle de source** : changements (un bouton par fichier supprime un nouveau fichier ou annule ses
  modifications, après confirmation), diff, commit, push, pull (**⤓ Pull** quand il y a des commits à récupérer, en avance rapide seulement : rien n'est fusionné tout seul), pull request (titre et description écrits par l'IA depuis
  les commits de la branche, via `odev ai --headless`), changement de branche (un clic sur son nom : branches locales
  ou seulement sur GitHub ; les modifications non commitées suivent, après confirmation), worktrees (Push et le
  contrôle de source suivent celui où l'IA travaille maintenant ; ceux qui ont des commits à envoyer restent dans la liste ; le bouton
  **Nettoyer…** retire, après confirmation, les copies qui ne perdent rien : aucune modification et déjà envoyées sur le
  serveur, ou dont le dossier a disparu ; ni les worktrees d'odev, ni ceux utilisés ces dernières 24 h), hooks git,
  version d'Odoo (lue dans les `__manifest__.py`) dans la barre d'état.
  Dans la liste, l'en-tête d'un dossier montre où en est le projet maintenant ; une conversation montre la branche
  sur laquelle elle a travaillé (lue dans la conversation, Claude et Copilot), grisée quand le dossier l'a quittée,
  et sa **pull request** (`#123`, couleur selon ouverte / brouillon / fusionnée / fermée, clic pour l'ouvrir) :
  vos PR GitHub, lues avec `gh`, ou celles d'un dépôt Forgejo / Gitea avec `tea` (seulement le compte `tea` du
  serveur du dépôt, jamais un autre), avec l'état de ses vérifications (runners : ✓ réussies, ✗ échouées, ● en cours,
  le détail au survol). Lues toutes les 5 minutes par dépôt, toutes les 30 secondes tant que des vérifications
  tournent (Réglages → Interface pour couper).
  L'onglet **Pull request** du contrôle de source liste les **vérifications** de la PR de la branche (GitHub avec
  `gh pr checks`, Forgejo avec `tea`) : échouées d'abord, puis en cours et réussies, avec leur durée ; un clic ouvre le
  journal du job. Suivies toutes les 15 secondes tant qu'une tourne. Sur Forgejo, l'onglet montre aussi la PR.
  Git tourne hors du sandbox d'odev, dans des dossiers que l'agent peut modifier, donc Odesk l'enferme à son tour :
  - Odesk refuse un dépôt dont la configuration locale lance une commande (`filter.*`, `core.sshCommand`…, sauf le
    filtre de git-lfs) ; le panneau dit alors quel réglage et quoi faire.
  - Les lectures (état, diff, historique) et le commit, hooks compris, tournent dans bwrap (Linux) ou sandbox-exec
    (macOS) : ils voient le dépôt, le système et les outils du PATH, mais pas le reste du dossier personnel (clés,
    tokens, réglages d'Odesk). Ils n'écrivent que dans le dépôt et le cache de pre-commit.
  - Fetch, pull et push ont besoin des identifiants de l'utilisateur, donc ils tournent dehors, sans hooks. Le hook
    `pre-push` est lancé avant, dans le sandbox, et un échec annule le push.
  - Quand un commit, un pull ou un push échoue, le bouton **Demander à l'IA de corriger** confie l'erreur à la conversation
    ouverte (si elle travaille dans ce dépôt) : la sortie est enregistrée dans `.git/odesk/` (jamais commitée) et
    l'IA reçoit la consigne de la lire et de corriger la cause : elle refait le commit, mais ne pousse pas (elle ne
    le peut pas depuis son sandbox) ; on repousse depuis Odesk.
  - Un commit signé par GPG ne fonctionne pas depuis Odesk, car `~/.gnupg` reste caché : faire ce commit dans un
    terminal.
- **Base de données d'une nouvelle conversation** : une liste, « Pas de base » puis les bases locales, rangées en
  « Avec données de démo » et « Copies de client ». La conversation travaille sur une copie jetable, effacée à
  la fin. Comme pour odev, une base sans données de démo ou neutralisée est prise pour la copie d'une base client et
  demande de retaper son nom ; le choix est journalisé (`db.choice`).
- **Détection de secrets** : au lancement d'une conversation, puis à la demande depuis la barre d'état, les dossiers de
  la conversation sont analysés par `odev ai-scan` (gitleaks). Le rapport liste règle et `fichier:ligne`, jamais les
  valeurs ; un onglet porte un ⚠ s'il y a des résultats. Le journal garde le statut, le nombre et les règles
  (`secrets.scan`). Sans gitleaks ou avec un odev trop ancien, la barre d'état l'indique sans erreur.
  Au démarrage (au clic pour un onglet différé, pas à la restauration), l'analyse se termine avant le terminal : s'il y
  a des résultats, une fenêtre les liste et le démarrage attend « Lancer quand même » (journalisé `secrets.override`,
  règles et nombre seulement) ou « Annuler ». L'étendue du scan se règle dans Réglages → Avancé (scan complet — rapide
  sur les dépôts Odoo, seulement les fichiers locaux et ignorés dans les dossiers git, ou désactivé, écrit dans
  `ai.scan_mode` d'`odev.cfg`). Odesk n'ajoute jamais `--allow-secrets` : `odev ai` refait sa propre
  analyse et peut redemander dans le terminal.
- **Consignes d'une conversation** (bouton « Consignes ») : la liste de tous les fichiers de consignes que l'IA lit,
  dans l'ordre (consignes générales `~/.claude/CLAUDE.md`, `CLAUDE.md` des dossiers parents, imports `@`, sous-dossiers
  lus à la demande, fichiers cités par leur chemin `~/…` et ouverts quand les consignes le demandent), et ceux qu'elle ne lit pas : sous Linux, le sandbox ne monte pas les dossiers au-dessus de la
  conversation. Un clic ouvre le fichier dans un seul éditeur, modifiable en clair. Un dossier de la conversation sans
  consignes a sa ligne pour les écrire : elles vont dans son `AGENTS.md`, qu'Odesk fait importer par un `CLAUDE.md`
  (`@AGENTS.md`), Claude Code ne lisant pas `AGENTS.md` de lui-même.
- **Skills** (activation + PR distante), rangés par dépôt (repliés : un clic sur le dépôt montre ses skills), chacun avec sa branche à côté de son nom (toutes celles du dépôt ; une autre que
  celle de ps-ai-skills demande odev-plugin-ai 1.8.1), puis vos propres skills (ceux posés à la main dans `~/.claude/skills`,
  `~/.copilot/skills`…) ; édition d'`odev.cfg` et de `~/.agents/` (`AGENTS.md`, arborescence et fichiers
  référencés, y compris ceux que cite un fichier référencé, historique git local).
- **Réseau du sandbox** : filtre réseau, activé par défaut, réglable dans Réglages → Domaines autorisés (`ai.net_filter`
  d'`odev.cfg` : Désactivé, Observer seulement ou Activé ; Linux seulement, journalisé, désactiver demande confirmation), ou
  pour une seule conversation avec la case **Filtre réseau** de Nouvelle conversation (`--net-filter`, avec un
  odev-plugin-ai qui la connaît) ; avant d'utiliser le token GitHub d'une autre organisation que celle du dossier, odev
  le demande (« L'agent veut utiliser ton accès GitHub à l'organisation … », pour une fois ou cette conversation) ; questions d'odev (réponse proposée : « Cette conversation », ou « Une fois » dans les
  réglages ; « Toujours autoriser » ajoute le site à la liste commune, « Toujours bloquer » le refuse partout sans plus
  demander, y compris dans les conversations déjà ouvertes), historique (par domaine ou chronologique) et règles ; domaines autorisés
  par espace (`ai.net_allow_<espace>` d'`odev.cfg`) à ajouter ou retirer dans les réglages, chaque changement
  journalisé. La pastille réseau en bas compte les connexions de la conversation affichée ; grisée, « réseau : non
  filtré », elle dit que celle-ci passe sans le filtre. La liste commune (`ai.net_allow`) marque les domaines par défaut d'odev-plugin-ai
  (`net_allow_defaults.txt`) : chacun se retire, et **Sync** remet ceux qui manquent, les défauts ajoutés depuis
  l'installation compris. Les sites bloqués (`ai.net_deny`) sont listés à part, chacun se retire d'un clic.
- **Tokens GitHub** (si `gh` est installé) : un token fine-grained par organisation, enregistré chiffré par odev
  (`odev ai-token`), jamais par Odesk ; un avertissement signale un token trop large. Le `gh` de la machine n'est pas
  concerné, la sandbox ne le voit pas.
- **Correctifs et mises à jour** (Vérification, menu ⬆) : chacun tourne dans son onglet, sous « Tâches ». Ctrl+C
  l'arrête ; une fois fini, un shell reste ouvert dans l'onglet pour taper d'autres commandes (Relancer, Ctrl+Maj+R, pour
  la refaire). L'onglet se ferme à la main.
- **Canal de mise à jour d'odev** (`main` / `beta`) dans Avancé, sans éditer `odev.cfg`.
- **Mise à jour d'Odesk** (Linux et macOS) : le bandeau des mises à jour signale une version plus récente, lue dans
  la dernière [release GitHub](https://github.com/odoo-odev/odesk/releases/latest) (`latest.json`, une fois par heure).
  Odesk la télécharge et vérifie sa signature avant tout : sous macOS, il remplace l'app lui-même ; sous Linux, il
  installe le paquet avec `dnf` / `apt-get` dans un terminal (mot de passe demandé). Relancer Odesk ensuite. Sans
  réponse de GitHub, sous Linux, la version du dépôt de paquets (cache de dnf ou d'apt) est proposée comme avant.
  Le bouton Mettre à jour de l'en-tête n'apparaît qu'après « Plus tard ».
- **Tokens d'une conversation** Claude, sommés depuis son transcript (lecture seule) et affichés dans la barre
  d'état avec un coût estimé « ≈ » ; la table de prix se règle dans Avancé.
- **Dossiers refusés** : ni le dossier personnel, ni un de ses dossiers principaux (Documents, Téléchargements… y compris
  sous macOS), ni un dossier système (`/`, `/etc`…), ni un dossier de clés ou de réglages (`~/.ssh`, `~/.aws`,
  `~/.config/odev`…) ne sont ouverts à l'agent, comme dossier de travail ou dossier ajouté : l'assistant dit pourquoi.
- **Vérification de la configuration** et assistant de première installation, jusqu'à l'extension PostgreSQL
  pgvector sans laquelle odev ne peut créer aucune base (installée par dnf, apt, pacman ou zypper ; sous macOS,
  voir <https://github.com/pgvector/pgvector#installation>).
- **Commandes lancées** : la page n'envoie jamais une ligne de commande. Une commande écrite par Odesk (correctif,
  mise à jour, script git) n'est lancée que si Odesk l'a préparée ; une commande réglée par l'utilisateur
  (lanceur, éditeur, gestionnaire de fichiers, navigateur, analyse de secrets) est un modèle dont Odesk remplit et
  protège les valeurs,
  lancé une fois accepté dans une fenêtre du système (« Nouvelle commande »). Retirer une ligne de
  `trusted-commands.json` la fait redemander.

> Anciennement « Odev Desk » : les installations existantes passent à Odesk par un simple
> `dnf upgrade` / `apt upgrade` (paquet `odesk`, la commande `odev-desk` lance toujours l'app),
> réglages et préférences conservés.

## Installer

Le .rpm (Fedora), le .deb (Ubuntu, Debian) et le .dmg (macOS, Apple Silicon et Intel) de chaque version sont sur
<https://github.com/odoo-odev/odesk/releases/latest>. Ensuite, Odesk se met à jour lui-même (menu Mettre à jour).

- Fedora : `sudo dnf install ./odesk-*.rpm` (pas `rpm -i`, qui n'installe pas les dépendances, WebKitGTK).
- Ubuntu / Debian : `sudo apt install ./odesk_*.deb`.
- macOS : ouvrir le .dmg et glisser Odesk dans Applications.

Le dépôt de paquets de SoEz reste servi pendant la transition :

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
- gitleaks (détection de secrets) : vérifié par l'assistant de démarrage, installé par apt, pacman ou brew ; sous
  Fedora et openSUSE, voir <https://github.com/gitleaks/gitleaks#installing>
- `gh auth login` pour proposer des modifications de skills

### Lancer

    npm install
    npm run dev       # fenêtre de dev
    npm run build     # .deb / .rpm (Linux), .dmg (macOS)
    npm run lint      # eslint, prettier, rustfmt, clippy
    npm run quality   # rapport polyscan (complexité, code mort, cycles)

Les badges ci-dessus sont régénérés à chaque commit par lefthook (`scripts/badges.mjs`, résultat dans
`docs/badges/`). Les conventions du projet sont dans `AGENTS.md` (importé par `CLAUDE.md`).

En CI (`.github/workflows/build.yml`, GitHub Actions), chaque push sur `main` vérifie le code (lint, tests) et
construit le .rpm et le .deb (x86_64 et arm64) et un .dmg universel. Quand la version de `tauri.conf.json` n'a pas
encore de release, ils deviennent la release `v<version>`, avec `latest.json` (`scripts/updater-manifest.mjs`), que
lit la mise à jour d'Odesk. Chaque fichier est signé par la clé du secret `TAURI_SIGNING_PRIVATE_KEY` (sa clé
publique est dans `tauri.conf.json`, `plugins.updater`) : sans ce secret, rien n'est publié. Changer de clé
empêcherait les Odesk déjà installés de se mettre à jour : la garder en lieu sûr. L'ancien workflow Forgejo
(`.forgejo/workflows/build.yml`) publie encore sur packages.soez.be le temps de la transition. Avec un Developer ID Apple dans les secrets du dépôt (`APPLE_CERTIFICATE`,
`APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, et pour la notarisation `APPLE_ID`, `APPLE_PASSWORD`,
`APPLE_TEAM_ID`), le .dmg est signé et notarisé. Sinon il n'est signé qu'ad hoc : au premier lancement,
Réglages Système → Confidentialité et sécurité → « Ouvrir quand même » (macOS 15 n'offre plus le clic droit → Ouvrir),
ou `xattr -dr com.apple.quarantine "/Applications/Odesk.app"`.

## Fichiers utilisés

| Quoi                        | Où                                                                                                                                                                                                                                                        |
| --------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Conversations               | `~/.claude/projects/*/*.jsonl` (lecture seule)                                                                                                                                                                                                            |
| Réglages par conversation   | `~/.config/odev-desk/conversations.json`                                                                                                                                                                                                                  |
| Conversations supprimées    | `~/.config/odev-desk/deleted.json` (identifiants des conversations retirées de la liste ; leurs fichiers ne sont pas touchés)                                                                                                                             |
| Réglages des dossiers       | `~/.config/odev-desk/projects.json` (dossiers supplémentaires, lanceurs, agent et yolo par dossier ; hors sandbox)                                                                                                                                        |
| Prix des tokens             | `~/.config/odev-desk/prices.json` (estimation du coût d'une conversation ; réglages > Avancé)                                                                                                                                                             |
| Espaces                     | `~/.config/odev-desk/profiles.json` (dossiers, couleur et réglages de chaque espace)                                                                                                                                                                      |
| Liens Google Drive          | `~/.config/odev-desk/drive-links.json` (dossiers Google Drive liés à des dossiers locaux, synchronisés via `rclone`, et état des fichiers Drive à la dernière synchronisation)                                                                            |
| Documents joints            | `~/.local/share/odesk/attachments/<horodatage>/` (joints à une conversation ou une tâche ; supprimés après 30 jours)                                                                                                                                      |
| Images collées              | `~/.local/share/odesk/clipboard/<conversation>/` (l'image collée, lisible par l'IA 30 secondes ; dossier supprimé après 30 jours)                                                                                                                         |
| Nouvelle version d'Odesk    | `~/.cache/odesk/update/` (Linux : le paquet téléchargé et vérifié, en attendant son installation ; remplacé au suivant)                                                                                                                                   |
| Vidéos de démo              | `~/.local/share/odesk-demo/` (macOS : `~/Library/Application Support/odesk-demo/`) : consignes de l'IA, enregistreur et voix naturelle                                                                                                                    |
| Instructions globales       | `~/.agents/` (dépôt git local pour `AGENTS.md` et ses fichiers ; sauvegarde de migration dans `~/.config/odev-desk/claude-md-history/`)                                                                                                                   |
| Commandes autorisées        | `~/.config/odev-desk/trusted-commands.json` (modèles de lanceur, d'éditeur, de dossier, de navigateur acceptés)                                                                                                                                           |
| Journal de sécurité         | `~/.config/odev-desk/audit.jsonl` (réponses réseau, pushs, analyses de secrets ; réglages > Journal ; tourne à 2 Mo)                                                                                                                                      |
| Config odev                 | `~/.config/odev/odev.cfg` (copie `odev.cfg.odev-desk.bak` au premier enregistrement)                                                                                                                                                                      |
| Bouton du navigateur        | `~/.config/odev-desk/bookmarklet.html` (page d'installation du bouton « Vers Odesk », réécrite à chaque ouverture depuis les réglages)                                                                                                                    |
| Bouton du navigateur activé | `~/.config/odev-desk/bookmarklet-authorized` (posé et retiré seulement par `odesk --bookmarklet on\|off`, jamais par l'application)                                                                                                                       |
| Configuration odev faite    | `~/.config/odev-desk/odev-setup.done` (créé quand `odev setup` aboutit depuis l'assistant ; avant, Odoo n'est pas téléchargé)                                                                                                                             |
| Skills                      | `<paths.repositories>/<dépôt>/skills/*/SKILL.md`, ps-ai-skills, puis ceux en plus de `[skills] repositories` (ex. bs-ai-skills), branches dans `[skills] branch` (ps-ai-skills) et `branches` ; vos propres skills dans le dossier de skills de chaque IA |
