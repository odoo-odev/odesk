# Odesk

![lines of code](docs/badges/loc.svg) ![rust](docs/badges/rust.svg) ![front-end](docs/badges/frontend.svg)
![polyscan](docs/badges/polyscan.svg) ![max complexity](docs/badges/complexity.svg)
![tauri](docs/badges/tauri.svg) ![rust edition](docs/badges/edition.svg) ![xterm.js](docs/badges/xterm.svg)
![version](docs/badges/version.svg)

Application desktop (Tauri 2, macOS + Linux) qui pilote `odev ai` pour les BA / Sales.

![Odesk : onglets par espace, terminal, contrôle de source et sortie](docs/screenshot.png)

## Fonctionnalités

En bref : Odesk liste vos conversations avec l'IA, les démarre dans le sandbox d'odev (en terminal ou en chat), range
leurs dossiers et fichiers par espace, et ajoute ce qu'il faut autour pour le travail Odoo (tâches, bases, modules,
vidéos de démo) et pour le code (git, pull requests), sans rien ouvrir de plus à l'IA que ce que vous choisissez.

- [Conversations](#conversations)
- [Conversations en chat](#conversations-en-chat)
- [Terminal](#terminal)
- [Espaces, dossiers et fichiers](#espaces-dossiers-et-fichiers)
- [Travail Odoo](#travail-odoo)
- [Contrôle de source](#contrôle-de-source)
- [Sécurité](#sécurité)
- [Interface et raccourcis](#interface-et-raccourcis)
- [Installation, mises à jour et réglages](#installation-mises-à-jour-et-réglages)

### Conversations

- **La liste** : les conversations Claude, Copilot, Antigravity et OpenCode, lues dans leurs dossiers locaux.
- **Les onglets** : groupés par espace ou par dossier, style cerné ou raccordé comme Chrome (Réglages → Interface).
  L'icône de l'IA respire quand le terminal travaille ; un groupe replié montre son nombre d'onglets dans une pastille.
- **Supprimer** (clic droit ou ⋮ sur une conversation) : la retire de la liste après confirmation, quelle que soit son
  IA ; « Annuler » la fait revenir. Ses fichiers restent où l'IA les a écrits.
- **La barre d'état** montre la dernière activité de la conversation ouverte (« il y a 5 min », date exacte au survol)
  et ses **tokens** (Claude, sommés depuis son transcript, en lecture seule) avec un coût estimé « ≈ » ; la table de
  prix se règle dans Réglages → Avancé.
- **La commande de lancement** : à côté du dossier, un bouton au nom du programme qui a démarré la conversation
  (`odev ai`, `sarang`…) montre la commande complète comme dans un terminal (`cd` dans le dossier, puis une option par
  ligne), avec « Copier » pour la coller telle quelle.
- **L'IA de départ** : celle choisie pour le dossier (Réglages du projet), sinon celle de l'espace, sinon la dernière
  lancée dans l'espace (Antigravity pour un espace perso, Claude pour le travail, par exemple).

#### Nouvelle conversation

- Le message d'abord (le curseur y attend), puis une ligne de pastilles pour le dossier, les autres dossiers et la
  base ; chacune ouvre son panneau en dessous.
- Le dossier propose les derniers utilisés et ceux des espaces (sans `*`), même avant leur première conversation ;
  « Parcourir ou créer… » en ouvre un autre, ou en crée un avec le bouton du sélecteur de fichiers.
- « Sans dossier » : une discussion ponctuelle, qui ne partage rien avec les autres. Une ligne sous les pastilles le dit
  et propose de choisir un dossier, pour un client ou un sujet à suivre.
- **Ctrl+Entrée** démarre de n'importe où (le raccourci est écrit sur Démarrer), avec « Le saviez-vous ? » en dessous.
- **Documents** (PDF, captures…) : copiés hors du dossier de travail (pas de risque de les commiter), ouverts à l'agent
  (`-d`), gardés avec la conversation (une relance les rouvre) et supprimés après 30 jours sans usage. Aussi pour
  l'analyse d'une tâche et l'écriture d'un module.
- **Base de données** : « Pas de base », puis les bases locales, rangées en « Avec données de démo » et « Copies de
  client ». La conversation travaille sur une copie jetable, effacée à la fin. Comme pour odev, une base sans données
  de démo ou neutralisée est prise pour la copie d'une base client et demande de retaper son nom ; le choix est
  journalisé (`db.choice`). Une base n'est proposée que dans un espace où « Travail Odoo » est coché
  (Réglages → Espaces).
- **Autres façons de démarrer**, dans la flèche ▾ à côté de `+` (ou de « + Nouvelle conversation ») : analyser une
  tâche, écrire le module, remplir une base de démo, faire une vidéo de démo (voir [Travail Odoo](#travail-odoo)) ;
  l'assistant s'ouvre directement sur ce choix, `+` seul ouvre une conversation.

### Conversations en chat

Expérimental, à activer dans Réglages → Interface : une conversation s'affiche comme un chat au lieu d'un terminal,
toujours dans le sandbox d'odev (`odev ai --structured`). L'interrupteur n'est proposé qu'avec un odev-plugin-ai qui
connaît `--structured`.

**Ce qu'on voit**

- Réponses en markdown. Ce que fait l'assistant se replie en « N étapes » sous sa réponse, chaque étape avec ce qu'elle
  a donné : une modification de fichier montre les lignes retirées en rouge et ajoutées en vert (« +3 −1 » dans son
  titre). Un diff dans une réponse est coloré de la même façon.
- **Agents en parallèle** : quand l'IA lance des assistants (sous-agents) qui travaillent en même temps, chacun a sa
  carte dans le fil (consigne, étapes, réponse, bouton « Ouvrir ») et une bande « N agents au travail · Voir » s'affiche
  au-dessus de la zone de saisie. Le bouton **Agents** de l'en-tête (aussi en mode terminal) compte ceux au travail et
  ouvre leur panneau : la liste (au travail, terminé ou arrêté, depuis combien de temps, nombre d'étapes, dernière
  action), et un clic sur l'un d'eux montre tout son travail, mis à jour en direct, même lancé en arrière-plan et
  après la fin de la conversation. Lu depuis les fichiers que Claude Code écrit pour chaque agent, sans rien modifier.
- La réflexion du modèle (un résumé de ce qu'il a pensé avant de répondre) se replie au-dessus de la réponse, affichée
  ou masquée dans Réglages → Chat, avec la police, la taille, l'interligne et la largeur du texte.
- Au démarrage, une carte coche chaque étape (vérification des dossiers, espace de travail, démarrage de l'assistant),
  remplit une barre et compte les secondes. Vous pouvez écrire tout de suite : le message attend au-dessus de la zone de
  texte et part dès que l'assistant est prêt.
- Une conversation reprise affiche ses échanges précédents dès le clic, pendant le démarrage ; les plus anciens se
  chargent en remontant.
- Une conversation Claude déjà ouverte ailleurs (un terminal, une autre app) n'est pas relancée une seconde fois : elle
  est suivie en direct, en lecture, et « Continuer ici » apparaît une fois fermée là-bas.
- Un lien vers un fichier dans une réponse l'ouvre comme depuis le panneau Fichiers (une image dans Odesk), seulement
  dans les dossiers de la conversation. Un bloc de commande a ses boutons Copier et Exécuter dans un terminal (demandé
  d'abord ; aussi au clic droit sur une commande choisie). Le clic droit sur un texte choisi propose aussi **Copier en
  Markdown**, qui garde titres, listes, gras, tableaux et code.
- Un clic dans le fil place le curseur dans la zone de saisie ; il y revient aussi quand vous revenez sur la fenêtre.
- Les sites contactés ou bloqués et les services que l'assistant lance (`localhost:…`, à ouvrir d'un clic)
  apparaissent dans le fil. Le dossier où il travaille est rappelé sous la zone de saisie ; un clic montre les dossiers
  qu'il voit.
- Connexion expirée : une carte le dit ; **Se reconnecter** ouvre sa connexion dans un terminal de cet ordinateur (hors
  sandbox), puis **Relancer**.

**Écrire**

- **Échap** arrête la réponse en cours, comme dans Claude ou ChatGPT.
- **Dicter** : le micro à côté d'Envoyer écrit ce que vous dites, puis envoie le message après quelques secondes de
  silence (décompte annulable en parlant, en tapant ou avec Échap). La voix est transformée en texte sur l'ordinateur,
  par `whisper-cli`, sans être envoyée ni enregistrée. Au premier clic, Odesk propose d'installer ce programme (aussi
  dans la vérification du système : compilé depuis une version fixe de whisper.cpp sous Linux, Homebrew sous macOS),
  puis de télécharger le modèle (181 Mo ; 547 Mo de plus pour « Plus précis »). Langue, précision, texte en direct et
  envoi automatique : Réglages → Chat → Dictée.
- Une image collée, glissée ou ajoutée avec le trombone part dans le message, sans créer de fichier (PNG, JPEG, GIF ou
  WebP, 5 Mo au plus). Un autre fichier est cité là où il est, sans copie, et attend en pastille jusqu'à l'envoi. S'il
  est hors des dossiers ouverts à la conversation, l'IA ne peut pas le voir : Odesk propose alors de le copier dans le
  dossier de la conversation.
- `@` propose les fichiers et dossiers de la conversation pendant la frappe (↑ ↓ puis Entrée ou Tab ; un dossier choisi
  montre son contenu). Dans un message envoyé, un clic sur un fichier cité l'ouvre.
- `/` ouvre le menu des commandes : celles d'Odesk (`/usage` en carte au-dessus du champ), et les commandes et skills
  annoncés par l'agent. Les réponses d'info s'affichent dans une carte fermable, sans encombrer le fil ; `/context` et
  `/usage` répondent tout de suite, même pendant que l'assistant travaille.
- Sous la zone de saisie, des pastilles changent le modèle en cours de conversation, le temps de réflexion (Claude et
  Copilot) et le mode : Demander, Édition auto, Plan et Auto (Maj+Tab passe au suivant, comme dans Claude Code).
  Auto est celui de Claude : il exécute ce qu'il juge sûr et vous demande en cas de doute.
- Un message envoyé pendant que l'assistant travaille attend en file au-dessus de la zone : envoyé ensuite tout seul,
  ou tout de suite avec **Envoyer maintenant**.
- Une question à choix multiples de l'assistant devient une carte où cliquer ses choix (ou écrire dans « Autre… »),
  envoyés en un clic. S'il y en a plusieurs, **Suivant** mène à la prochaine question sans réponse ; l'envoi n'est proposé
  qu'une fois toutes répondues.

**Autorisations** : les demandes de l'assistant (une commande, un fichier, un site hors de la liste de l'espace)
attendent sur une ligne en haut du champ de saisie, avec Autoriser / Refuser, plus Toujours autoriser / Toujours
bloquer pour les sites, et Passer en auto (toujours avec Claude ; avec les autres assistants, si le mode yolo est autorisé).
Au clavier : **Ctrl+Maj+A** autorise, **Ctrl+Maj+X** refuse. Les touches sont écrites sur les boutons de la demande
qu'elles concernent, une à la fois ; elles valent aussi pour la carte réseau d'une conversation en terminal.

**Autres assistants** : avec un plugin plus récent, Copilot, OpenCode et Antigravity s'affichent aussi en chat
(protocole ACP : mêmes étapes et mêmes demandes d'autorisation, modèle au choix, historique repris par l'agent
lui-même). Un espace qui démarre avec Sarang (sa propre commande, Réglages → Avancé) s'affiche aussi en chat, pour
Claude, Antigravity et Copilot.

**Tâches Odoo** : avec un plugin qui le permet, l'analyse d'une tâche et l'écriture d'un module (« Vers Odesk »
compris) s'ouvrent aussi en chat. Le premier message est celui qu'odev compose : ses consignes et le fichier où il a
rangé la tâche, que l'IA lit comme un document et non comme vos instructions. Sinon elles restent dans un terminal.

**Extensions de Claude Code** (les « mods » installés, comme un suivi de tâche Odoo) :

- leurs panneaux s'ouvrent à droite de la conversation, un onglet chacun (× pour le fermer ; le bord gauche se tire
  pour l'élargir, double-clic pour la largeur par défaut) ;
- leur ligne au-dessus de la zone de saisie, leurs messages et leur ligne d'état s'affichent aussi ;
- boutons, liens, champs et listes répondent comme dans l'app de Claude (la touche affichée sur un bouton l'actionne
  après un clic dans le panneau) ;
- Odesk n'exécute aucun code d'une extension dans sa fenêtre : il dessine ce qu'elle décrit et lui transmet vos clics.

### Terminal

- **Le terminal intégré** lance `odev ai`, donc le sandbox d'odev (bwrap sous Linux, seatbelt sous macOS). Pendant la
  vérification des dossiers, avant le démarrage, il le dit.
- **Une tâche copiée depuis Odoo** est signalée dans l'assistant, avec son numéro quand le navigateur le donne
  (Chrome), et odev la lit sans appui sur Entrée.
- **Coller une image** (Ctrl+V ou clic droit → Coller) : une capture, ou une image copiée dans Fichiers ou la
  visionneuse, arrive à l'agent comme image et non comme un chemin qu'il ne peut pas ouvrir (Linux). L'IA ne lit
  jamais le presse-papiers elle-même : Odesk lui passe l'image que vous collez, et rien d'autre (il faut un
  odev-plugin-ai qui connaît `--clipboard`).
- **Les liens** (Ctrl+clic, services en écoute) s'ouvrent dans le navigateur choisi (Réglages → Interface, ou par
  espace) ; ceux vers cet ordinateur (`localhost`, un Odoo lancé par l'IA…) peuvent aller dans un autre, le
  **Navigateur des liens de test** (un Chromium pour les tests, Chrome pour le reste). Clic droit sur un lien : l'ouvrir
  dans l'un ou l'autre (celui de test en premier pour `localhost`), ou le copier.
- **Les services** : la pastille en bas de la fenêtre liste les serveurs lancés dans toutes les conversations ouvertes
  (un Odoo démarré dans l'une reste visible depuis les autres, avec le nom de sa base si sa commande le donne), avec
  leur icône et le nom de leur conversation (ou du terminal du panneau du bas) : un clic sur ce nom y emmène.
- **Exécuter dans un terminal** (clic droit sur un texte sélectionné) : après confirmation (la commande est montrée en
  entier, Entrée confirme), elle tourne sur l'ordinateur, avec vos droits et hors du sandbox de la conversation (un
  `git push` que l'agent ne peut pas faire, par exemple), dans le terminal du panneau du bas déjà ouvert dans ce
  dossier s'il attend une commande, sinon dans un nouveau.
- **Le panneau du bas** : un terminal (Ctrl+Alt+T, son « + », ou Exécuter dans un terminal) s'ouvre dans le dossier de
  la conversation ouverte, en chat aussi. Fermer un terminal arrête tout ce qui y tourne (demandé d'abord si une
  commande est en cours). **⌨ N terminaux · N en cours**, en bas de la fenêtre, les compte même panneau masqué ; un
  clic les affiche.

### Espaces, dossiers et fichiers

#### Espaces

Réglages → Espaces, ou « Nouvel espace… » dans le menu des espaces. Un espace regroupe les conversations de certains
dossiers : travail, perso, un client…

- Une conversation va d'elle-même dans l'espace de son dossier (le dossier le plus précis l'emporte) et en prend la
  couleur, la section dans la liste et les réglages : IA de départ, autres dossiers ouverts à ses conversations, mode
  yolo ; sous « Avancé », la commande, le navigateur, le prompt de commit et les motifs.
- L'espace affiché se choisit sur la barre au-dessus de la liste (ou Ctrl+1 pour Tous, Ctrl+2 pour le premier…). Le
  bouton au bout de cette barre règle l'affichage : grouper par dossier, date ou IA, l'ordre, seulement les
  conversations ouvertes, déplier ou replier d'un niveau ; il porte un point quand la liste n'est pas affichée comme
  d'habitude.
- Avec « Tous », la liste fonctionne en accordéon : ouvrir un espace replie les autres, qui restent visibles en haut et
  en bas pendant que seul l'espace ouvert défile (Réglages → Interface → « Un seul espace ouvert à la fois » pour en
  garder plusieurs ouverts).
- Clic droit sur un dossier ou une conversation → **Ranger dans l'espace** : le dossier (et tout ce qu'il contient) y
  passe, ou dans un nouvel espace. Clic droit sur un espace du menu : n'afficher que lui, l'ouvrir dans une fenêtre,
  modifier les espaces.
- Les anciens groupes sont devenus des espaces au premier lancement, avec leurs dossiers, leur couleur et leurs
  réglages.

#### Dossiers et panneau Fichiers

Le dossier d'une conversation (un par client ou sujet) regroupe ses fichiers, ses consignes et sa mémoire. Le panneau
**Fichiers**, à côté de la conversation :

- montre ses dossiers en arbre, dépliés sur place : son dossier de travail d'abord (verrouillé), puis ceux ajoutés et
  ceux du projet ;
- le **+** au-dessus ajoute ou retire des dossiers ; le clic droit ou le **⋯** d'un dossier ajouté le retire, ou ouvre
  la page de son dépôt (GitHub, Forgejo…) ; le bouton **Dossiers** en donne le nombre ;
- glisser-déposer (les fichiers vont dans le dossier sélectionné), icônes en couleur par type (vidéos, sons et
  sous-titres compris), clic droit ou ⋮ pour le menu ;
- un clic ouvre : les images dans Odesk, les autres fichiers dans leur application habituelle, sauf ceux qui
  pourraient lancer un programme (script, raccourci, installeur, page web), montrés dans leur dossier.

Une petite marque dit où en est chaque fichier, avec git comme avec Google Drive (un dossier prend la plus importante
de ce qu'il contient ; l'info-bulle l'explique) :

| Marque       | Sens                                                                          |
| ------------ | ----------------------------------------------------------------------------- |
| **+** vert   | nouveau, pas encore envoyé                                                    |
| **●** orange | modifié ici, pas encore envoyé (avec git : pas encore poussé)                 |
| **↓** bleu   | modifié sur Google Drive, à récupérer                                         |
| **!** rouge  | modifié des deux côtés                                                        |
| nom grisé    | jamais envoyé (ignoré par git, ou exclu de la synchro : mots de passe, clés…) |
| **✓**        | sur le dossier du haut : tout est envoyé                                      |

**Google Drive** : un dossier peut être lié à un dossier Drive (en collant son lien ou en parcourant Mon Drive / Drives
partagés / Partagés avec moi) et synchronisé depuis le panneau Fichiers : **⇄ Synchro**, ou dans le menu ⋮ à côté
seulement récupérer / seulement envoyer. **Ctrl+Maj+D** ouvre le panneau et lance la synchro. Il faut `rclone`, réglable dans Réglages → Interface.

Pour ne pas oublier de synchroniser, la barre Google Drive du panneau dit ce qui attend (« ↑ 2 à envoyer · ↓ 1 à
récupérer ») ou « À jour », et un point orange apparaît sur le bouton **Dossier**, même panneau fermé. Odesk regarde
pour cela le dossier Drive lié à l'ouverture de la conversation, puis toutes les 5 minutes, et avec **Actualiser** ;
rien n'est envoyé ni récupéré sans que vous le demandiez.

La synchro ne bloque jamais et n'écrase le travail de personne, même à plusieurs sur un même Drive partagé :

- ce qui n'a changé que sur Drive est récupéré, ce qui n'a changé que chez vous est envoyé ;
- un fichier modifié des deux côtés garde votre version ; celle de Drive est enregistrée à côté
  (« notes (version Google Drive).md ») et le fichier est marqué dans le panneau. Rien n'en est envoyé tant que vous
  n'avez pas choisi : un clic sur le fichier montre les différences entre les deux versions (ou ouvre les deux, pour un
  document ou une image) et propose **Garder la mienne**, **Garder celle de Google Drive** ou **Garder les deux** ; la
  synchro suit aussitôt. Supprimer la copie revient à garder la vôtre ;
- un fichier supprimé d'un côté l'est aussi de l'autre (la corbeille de Drive le garde), sauf s'il a été modifié
  entre-temps : il revient alors.

#### Consignes et skills

- **Consignes d'une conversation** (bouton « Consignes ») : tous les fichiers de consignes que l'IA lit, dans l'ordre
  (consignes générales `~/.claude/CLAUDE.md`, `CLAUDE.md` des dossiers parents, imports `@`, sous-dossiers lus à la
  demande, fichiers cités par leur chemin `~/…`), et ceux qu'elle ne lit pas (sous Linux, le sandbox ne monte pas les
  dossiers au-dessus de la conversation). Un clic ouvre le fichier dans un éditeur, modifiable en clair. Un dossier sans
  consignes a sa ligne pour les écrire : elles vont dans son `AGENTS.md`, qu'Odesk fait importer par un `CLAUDE.md`
  (`@AGENTS.md`), Claude Code ne lisant pas `AGENTS.md` de lui-même.
- **Skills** (activation et PR distante) : rangés par dépôt (un clic sur le dépôt montre ses skills), chacun avec sa
  branche à côté de son nom (une autre que celle de ps-ai-skills demande odev-plugin-ai 1.8.1), puis vos propres
  skills (posés à la main dans `~/.claude/skills`, `~/.copilot/skills`…).
- **Consignes globales** : édition de `~/.agents/` (`AGENTS.md`, son arborescence et les fichiers qu'il cite, y compris
  ceux que cite un fichier cité), avec un historique git local.

### Travail Odoo

#### Tâches Odoo en un clic

Désactivé par défaut : s'active dans un terminal avec `odesk --bookmarklet on`, se coupe avec `off`, `status` dit où il
en est. Sur Mac, la commande s'écrit en entier : `/Applications/Odesk.app/Contents/MacOS/odesk --bookmarklet on`. Selon
sa version, macOS peut demander si Odesk a le droit de lire ce qui a été copié dans le navigateur : accepter.

- Réglages → Interface → Outils Odoo → « Ajouter à mon navigateur… » montre comment glisser le bouton « Vers Odesk »
  dans la barre de favoris. La première fois, le navigateur demande d'ouvrir Odesk.
- Sur une tâche Odoo, ce bouton copie la tâche (titre, description, lien) et ouvre Odesk (lien `odesk://task`, sans
  contenu) : un bandeau propose d'analyser la tâche ou d'écrire le module, avec son numéro déjà rempli. Sur une
  sous-tâche, c'est bien elle qui est prise, pas sa tâche mère.
- Quand la tâche indique la base du client (champ `saas_database_url` d'odoo.com), le bouton la lit aussi : l'assistant
  ouvre « Depuis une URL Odoo… » avec cette base et la vérifie aussitôt (avec la tâche pour motif) pour trouver son
  dépôt, à cloner s'il ne l'est pas encore.
- Le texte caché de la description (invisible à l'écran : blanc sur blanc, taille nulle…), qui pourrait donner des
  ordres à l'IA, n'est pas copié, et le bouton le signale.
- Désactivé, le réglage n'apparaît pas et le lien `odesk://task` est ignoré.

#### Analyser une tâche, écrire un module

- **Depuis une URL Odoo…** (avec `odev-plugin-hosted`) : vérifie l'adresse d'une base (`odev info`), sélectionne son
  dépôt s'il est déjà cloné, ou le clone (`odev clone`) avant de démarrer.
- **Le plan d'abord** : avec Claude Code, « Écrire le module » propose (coché par défaut) de montrer le plan du module
  avant de l'écrire (`odev scaffold --plan`) : l'IA explore, présente ce qu'elle compte construire, et n'écrit rien
  avant votre accord.
- **Une tâche est écrite par d'autres** : odev la donne à l'IA comme un fichier à lire, pas comme vos instructions ;
  pendant ces sessions, GitHub est en lecture seule et chaque commande demande votre accord.

#### Vidéo de démo

Flèche ▾ à côté de `+` → Vidéo de démo (désactivable dans Réglages → Interface → Outils Odoo). Il faut `ffmpeg`.

- Décrivez la démo avec vos mots : titre, public, applications et produits, ce qu'il faut montrer, langue, voix,
  fichiers voulus.
- L'IA prépare une base Odoo avec des données crédibles, écrit un scénario modifiable (`demo/demo.yaml`), le vérifie
  puis enregistre la vidéo : curseur visible, éléments mis en évidence, écrans de titre et de résumé, voix off et
  sous-titres.
- Fichiers dans `demo/out/`, au choix : vidéo sous-titrée, vidéo sans sous-titres, sous-titres `.srt`, voix seule
  `.wav`.
- Demandez ensuite des changements en langage courant (« plus lent », « en anglais », « sans sous-titres ») : elle
  refait la vidéo.
- **Voix naturelle** (Piper, hors ligne) : à télécharger une fois par langue, français ou anglais (~90 Mo, chaque
  fichier vérifié), depuis Réglages → Interface → Outils Odoo ou depuis le formulaire. Sans elle, voix robotique
  (espeak-ng, ou celle de macOS), sinon sous-titres seuls.

### Contrôle de source

- **Changements** : un bouton par fichier supprime un nouveau fichier ou annule ses modifications, après confirmation ;
  diff, commit, push.
- **Pull** : **⤓ Pull** apparaît quand il y a des commits à récupérer, en avance rapide seulement (rien n'est fusionné
  tout seul).
- **Pull request** : titre et description écrits par l'IA depuis les commits de la branche (`odev ai --headless`).
  L'onglet **Pull request** liste ses **vérifications** (GitHub avec `gh pr checks`, Forgejo avec `tea`) : échouées
  d'abord, puis en cours et réussies, avec leur durée ; un clic ouvre le journal du job. Suivies toutes les 15 secondes
  tant qu'une tourne. Sur Forgejo, l'onglet montre aussi la PR.
- **Branches** : un clic sur son nom en change (branches locales ou seulement sur GitHub) ; les modifications non
  commitées suivent, après confirmation.
- **Worktrees** : Push et le contrôle de source suivent celui où l'IA travaille maintenant ; ceux qui ont des commits à
  envoyer restent dans la liste. **Nettoyer…** retire, après confirmation, les copies qui ne perdent rien (aucune
  modification et déjà envoyées, ou dont le dossier a disparu), jamais les worktrees d'odev ni ceux utilisés ces
  dernières 24 h.
- Hooks git, et version d'Odoo (lue dans les `__manifest__.py`) dans la barre d'état.
- **Dans la liste**, l'en-tête d'un dossier montre où en est le projet ; une conversation montre la branche sur
  laquelle elle a travaillé (Claude et Copilot), grisée quand le dossier l'a quittée, et sa **pull request** (`#123`,
  couleur selon ouverte / brouillon / fusionnée / fermée, clic pour l'ouvrir) avec l'état de ses vérifications (✓
  réussies, ✗ échouées, ● en cours, le détail au survol). Vos PR GitHub sont lues avec `gh`, celles d'un dépôt
  Forgejo / Gitea avec `tea` (seulement le compte `tea` du serveur du dépôt) ; toutes les 5 minutes par dépôt, toutes
  les 30 secondes tant que des vérifications tournent (Réglages → Interface pour couper).
- **En cas d'échec** d'un commit, d'un pull ou d'un push, **Demander à l'IA de corriger** confie l'erreur à la
  conversation ouverte (si elle travaille dans ce dépôt) : la sortie est enregistrée dans `.git/odesk/` (jamais
  commitée) et l'IA la lit et corrige la cause. Elle refait le commit mais ne pousse pas (elle ne le peut pas depuis
  son sandbox) : on repousse depuis Odesk.

**Git enfermé** : git tourne hors du sandbox d'odev, dans des dossiers que l'agent peut modifier, donc Odesk l'enferme
à son tour.

- Odesk refuse un dépôt dont la configuration locale lance une commande (`filter.*`, `core.sshCommand`…, sauf le filtre
  de git-lfs) ; le panneau dit quel réglage et quoi faire.
- Les lectures (état, diff, historique) et le commit, hooks compris, tournent dans bwrap (Linux) ou sandbox-exec
  (macOS) : ils voient le dépôt, le système et les outils du PATH, mais pas le reste du dossier personnel (clés,
  tokens, réglages d'Odesk), et n'écrivent que dans le dépôt et le cache de pre-commit.
- Fetch, pull et push ont besoin de vos identifiants, donc ils tournent dehors, sans hooks. Le hook `pre-push` est
  lancé avant, dans le sandbox, et un échec annule le push.
- Un commit signé par GPG ne fonctionne pas depuis Odesk, car `~/.gnupg` reste caché : faire ce commit dans un
  terminal.

### Sécurité

- **Détection de secrets** : au lancement d'une conversation, puis à la demande depuis la barre d'état, ses dossiers
  sont analysés par `odev ai-scan` (gitleaks).
  - Le rapport liste règle et `fichier:ligne`, jamais les valeurs ; un onglet porte un ⚠ s'il y a des résultats. Le
    journal garde le statut, le nombre et les règles (`secrets.scan`).
  - Au démarrage (au clic pour un onglet différé, pas à la restauration), l'analyse se termine avant le terminal : s'il
    y a des résultats, une fenêtre les liste et le démarrage attend « Lancer quand même » (journalisé
    `secrets.override`, règles et nombre seulement) ou « Annuler ».
  - L'étendue se règle dans Réglages → Avancé (`ai.scan_mode` d'`odev.cfg`) : scan complet (rapide sur les dépôts
    Odoo), seulement les fichiers locaux et ignorés dans les dossiers git, ou désactivé.
  - Odesk n'ajoute jamais `--allow-secrets` : `odev ai` refait sa propre analyse et peut redemander dans le terminal.
    Sans gitleaks ou avec un odev trop ancien, la barre d'état l'indique sans erreur.
- **Réseau du sandbox** : un filtre réseau, activé par défaut (Linux seulement).
  - Réglable dans Réglages → Domaines autorisés (`ai.net_filter` d'`odev.cfg` : Désactivé, Observer seulement ou
    Activé ; désactiver demande confirmation, chaque changement est journalisé), ou pour une seule conversation avec la
    case **Filtre réseau** de Nouvelle conversation (`--net-filter`, avec un odev-plugin-ai qui la connaît).
  - Les questions d'odev sur un site : « Cette conversation » est proposé (« Une fois » dans les réglages) ;
    « Toujours autoriser » ajoute le site à la liste commune, « Toujours bloquer » le refuse partout sans plus
    demander, y compris dans les conversations déjà ouvertes.
  - Domaines autorisés par espace (`ai.net_allow_<espace>`), à ajouter ou retirer dans les réglages ; historique (par
    domaine ou chronologique) et règles.
  - Ce que Chrome contacte de lui-même quand l'IA ouvre une page (mises à jour, dictionnaire, horloge) est refusé sans
    question ; l'historique le garde, et un de ces sites ajouté aux domaines autorisés passe.
  - La liste commune (`ai.net_allow`) marque les domaines par défaut d'odev-plugin-ai (`net_allow_defaults.txt`) :
    chacun se retire, et **Sync** remet ceux qui manquent, y compris les défauts ajoutés depuis l'installation. Les
    sites bloqués (`ai.net_deny`) sont listés à part, chacun se retire d'un clic.
  - La pastille réseau en bas compte les connexions de la conversation affichée ; grisée, « réseau : non filtré », elle
    dit que celle-ci passe sans le filtre.
- **Tokens GitHub** (si `gh` est installé) : un token fine-grained par organisation, enregistré chiffré par odev
  (`odev ai-token`), jamais par Odesk ; un avertissement signale un token trop large. Avant d'utiliser le token d'une
  autre organisation que celle du dossier, odev le demande (« L'agent veut utiliser ton accès GitHub à l'organisation
  … », pour une fois ou cette conversation). Le `gh` de la machine n'est pas concerné : le sandbox ne le voit pas.
- **Dossiers refusés** : ni le dossier personnel, ni un de ses dossiers principaux (Documents, Téléchargements… y
  compris sous macOS), ni un dossier système (`/`, `/etc`…), ni un dossier de clés ou de réglages (`~/.ssh`, `~/.aws`,
  `~/.config/odev`…) ne sont ouverts à l'agent, comme dossier de travail ou dossier ajouté : l'assistant dit pourquoi.
- **Commandes lancées** : la page n'envoie jamais une ligne de commande. Une commande écrite par Odesk (correctif, mise
  à jour, script git) n'est lancée que si Odesk l'a préparée. Une commande réglée par vous (lanceur, éditeur,
  gestionnaire de fichiers, navigateur, analyse de secrets) est un modèle dont Odesk remplit et protège les valeurs,
  lancé une fois accepté dans une fenêtre du système (« Nouvelle commande ») ; retirer une ligne de
  `trusted-commands.json` la fait redemander.

### Interface et raccourcis

- **Palette** (Ctrl+P, Ctrl+Shift+P dans le terminal) : onglets, conversations, dossiers et commandes en une recherche
  approximative comme dans VS Code (`lvpl` trouve « Leave Plan », mots dans n'importe quel ordre, sans accents) ; `>`
  au début pour les commandes seules ; ce qui est choisi souvent et récemment remonte. « Nouvelle conversation dans … »
  démarre avec l'IA du projet ou celle de l'espace (aussi via `+` ou Maj+Entrée sur un onglet ou une conversation).
  Dès trois lettres, elle cherche aussi dans ce qui a été dit dans les conversations Claude et montre le passage trouvé.
- **Recherche** : la loupe en haut de la liste (ou Ctrl+K) ; Échap la referme. Elle cherche dans les titres, les
  dossiers et ce qui a été dit dans les conversations Claude : tous les mots, dans n'importe quel ordre, avec ou sans
  accents. Copilot et les autres IA : titre et dossier seulement.
- **Recherche dans les réglages** : le champ en haut à gauche des Réglages trouve un réglage par son nom, sa description
  ou ses choix, sans accents ni majuscules à respecter ; un clic l'ouvre et le met en évidence.
- **Raccourcis clavier à votre main** : Réglages → Raccourcis clavier (ou F1) les liste ; **Modifier** à côté de l'un
  d'eux attend les nouvelles touches (Ctrl ou Alt avec une touche, ou F1 à F12 ; Échap annule), **Par défaut** le
  remet, et les menus affichent les touches choisies. Échap reste réservé à fermer une fenêtre et à arrêter une
  réponse ; sur macOS, il ne fait plus sortir la fenêtre du plein écran.
- **Taille de l'interface** (Réglages → Interface, de 90 à 160 %) : agrandit toute la fenêtre, conversation comprise ;
  la taille du texte de la conversation seule se règle à part (Réglages → Terminal, ou Ctrl+= / Ctrl+-).
- **Liste masquée** (Ctrl+B) : une poignée reste au bord gauche ; la pointer (ou cliquer dessus) fait glisser la liste
  par-dessus le terminal, le temps de changer de conversation (Réglages → Interface → Ouvrir la liste au survol pour
  le couper).
- **Le bas de la liste** : « Réglages et aide » (Réglages, nouvelle fenêtre, raccourcis, nouveautés), et la part de
  votre abonnement déjà utilisée par l'assistant de la conversation ouverte : session de 5 heures et semaine pour
  Claude et Antigravity (pour la famille du modèle choisi), mois pour Copilot (demandé à GitHub), plus la semaine
  propre à un modèle quand Claude en compte une (Fable). Au survol, quand elle repart ; un clic en ouvre le détail ;
  Réglages → Interface pour la masquer. En chat, une barre « Contexte » montre ce que l'assistant garde encore en tête,
  à jour après chaque réponse (un clic en montre le détail, comme `/context`).
- **Le « ⋯ »** en haut à droite regroupe ce qui touche la conversation ouverte.
- **Une seule fenêtre** : lancer Odesk alors qu'il est déjà ouvert ramène sa fenêtre au lieu d'en ouvrir une seconde.

### Installation, mises à jour et réglages

- **Vérification de la configuration** et assistant de première installation, jusqu'à l'extension PostgreSQL pgvector
  sans laquelle odev ne peut créer aucune base (installée par dnf, apt, pacman ou zypper ; sous macOS, voir
  <https://github.com/pgvector/pgvector#installation>).
- **Correctifs et mises à jour** (Vérification, menu ⬆) : chacun tourne dans son onglet, sous « Tâches ». Ctrl+C
  l'arrête ; une fois fini, un shell reste ouvert dans l'onglet pour taper d'autres commandes (Relancer, Ctrl+Maj+R,
  pour la refaire). L'onglet se ferme à la main.
- **Mise à jour d'Odesk** (Linux et macOS) : le bandeau des mises à jour signale une version plus récente, lue dans la
  dernière [release GitHub](https://github.com/odoo-odev/odesk/releases/latest) (`latest.json`, une fois par heure).
  Odesk la télécharge et vérifie sa signature avant tout : sous macOS, il remplace l'app lui-même ; sous Linux, il
  installe le paquet avec `dnf` / `apt-get` dans un terminal (mot de passe demandé). Relancer Odesk ensuite. Sans
  réponse de GitHub, sous Linux, la version du dépôt de paquets (cache de dnf ou d'apt) est proposée comme avant. Le
  bouton Mettre à jour de l'en-tête n'apparaît qu'après « Plus tard ».
- **Canal de mise à jour d'odev** (`main` / `beta`) dans Réglages → Avancé, sans éditer `odev.cfg`.
- **Serveur d'IA** (Nouvelle conversation, flèche ▾ à côté de Claude) : Claude utilise les serveurs d'Anthropic, ou un
  autre, celui d'Odoo par exemple. **Ajouter un serveur…** prend le fichier de réglages Claude fourni par l'équipe et en
  garde une copie privée ; les fichiers `~/.claude/settings-<nom>.json` déjà présents sont proposés d'office. Le choix
  vaut pour la conversation, qui le garde quand elle est reprise ; **Utiliser … par défaut** le garde pour les
  suivantes, `odev ai` dans un terminal compris (`ai.claude_settings` dans la config d'odev). Odesk propose d'autoriser
  l'adresse du serveur si le filtre réseau ne la connaît pas, et affiche le serveur utilisé, jamais le jeton. Avec une
  commande de lancement personnalisée, y ajouter `[{settings}]`. Proposé avec un plugin qui connaît `--settings`.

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

| Quoi                        | Où                                                                                                                                                                                                                                                                                                                              |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Conversations               | `~/.claude/projects/*/*.jsonl` (lecture seule)                                                                                                                                                                                                                                                                                  |
| Réglages par conversation   | `~/.config/odev-desk/conversations.json`                                                                                                                                                                                                                                                                                        |
| Conversations supprimées    | `~/.config/odev-desk/deleted.json` (identifiants des conversations retirées de la liste ; leurs fichiers ne sont pas touchés)                                                                                                                                                                                                   |
| Réglages des dossiers       | `~/.config/odev-desk/projects.json` (dossiers supplémentaires, lanceurs, agent et yolo par dossier ; hors sandbox)                                                                                                                                                                                                              |
| Prix des tokens             | `~/.config/odev-desk/prices.json` (estimation du coût d'une conversation ; réglages > Avancé)                                                                                                                                                                                                                                   |
| Espaces                     | `~/.config/odev-desk/profiles.json` (dossiers, couleur et réglages de chaque espace)                                                                                                                                                                                                                                            |
| Liens Google Drive          | `~/.config/odev-desk/drive-links.json` (dossiers Google Drive liés à des dossiers locaux, synchronisés via `rclone`, état des fichiers des deux côtés à la dernière synchronisation, fichiers modifiés des deux côtés)                                                                                                          |
| Documents joints            | `~/.local/share/odesk/attachments/<horodatage>/` (joints à une conversation ou une tâche ; supprimés après 30 jours)                                                                                                                                                                                                            |
| Images collées              | `~/.local/share/odesk/clipboard/<conversation>/` (l'image collée, lisible par l'IA 30 secondes ; dossier supprimé après 30 jours)                                                                                                                                                                                               |
| Nouvelle version d'Odesk    | `~/.cache/odesk/update/` (Linux : le paquet téléchargé et vérifié, en attendant son installation ; remplacé au suivant)                                                                                                                                                                                                         |
| Dictée                      | `~/.local/share/odesk/voice/` (modèles téléchargés) ; `~/.local/bin/whisper-cli` sous Linux                                                                                                                                                                                                                                     |
| Vidéos de démo              | `~/.local/share/odesk-demo/` (macOS : `~/Library/Application Support/odesk-demo/`) : consignes de l'IA, enregistreur et voix naturelle                                                                                                                                                                                          |
| Instructions globales       | `~/.agents/` (dépôt git local pour `AGENTS.md` et ses fichiers ; sauvegarde de migration dans `~/.config/odev-desk/claude-md-history/`)                                                                                                                                                                                         |
| Commandes autorisées        | `~/.config/odev-desk/trusted-commands.json` (modèles de lanceur, d'éditeur, de dossier, de navigateur acceptés)                                                                                                                                                                                                                 |
| Journal de sécurité         | `~/.config/odev-desk/audit.jsonl` (réponses réseau, pushs, analyses de secrets ; réglages > Journal ; tourne à 2 Mo)                                                                                                                                                                                                            |
| Config odev                 | `~/.config/odev/odev.cfg` (copie `odev.cfg.odev-desk.bak` au premier enregistrement)                                                                                                                                                                                                                                            |
| Serveurs d'IA de Claude     | `~/.claude/settings-<nom>.json` (adresse, modèle et jeton ; lisible par vous seul quand Odesk le crée)                                                                                                                                                                                                                          |
| Bouton du navigateur        | `~/.config/odev-desk/bookmarklet.html` (page d'installation du bouton « Vers Odesk », réécrite à chaque ouverture depuis les réglages)                                                                                                                                                                                          |
| Bouton du navigateur activé | `~/.config/odev-desk/bookmarklet-authorized` (posé et retiré seulement par `odesk --bookmarklet on\|off`, jamais par l'application)                                                                                                                                                                                             |
| Configuration odev faite    | `~/.config/odev-desk/odev-setup.done` (créé quand `odev setup` aboutit depuis l'assistant ; avant, Odoo n'est pas téléchargé)                                                                                                                                                                                                   |
| Skills                      | `<paths.repositories>/<dépôt>/skills/*/SKILL.md`, ps-ai-skills, puis ceux en plus de `[skills] repositories` (ex. bs-ai-skills), branche de chacun dans cette même liste (`dépôt:branche`), ou dans `[skills] branch` et `branches` avec un ancien plugin AI d'odev ; vos propres skills dans le dossier de skills de chaque IA |
