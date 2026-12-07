# Architecture — DBD Map Overlay (portage Rust)

Portage de [DBD Map Overlay](https://github.com/LucaFontanot/dbd-map-overlay) (Electron) en Rust : shell Tauri 2, interface Leptos 0.8 (CSR, wasm32), moteur de détection et OCR natifs. Le fonctionnement d'origine est cartographié dans `docs/upstream/*.md` ; les écarts assumés sont listés dans `docs/parite.md`.

## Crates

| Crate | Rôle | Dépend de |
|---|---|---|
| `crates/core` (`dbd-core`) | Domaine pur, compilable en wasm32 : catalogue et matcher de maps, réglages typés (`Settings`, `SettingChange`), géométrie de l'overlay, accélérateurs, URL du schéma `dbdimg`, **contrat IPC** (`ipc.rs`). | — |
| `crates/detector` (`dbd-detector`) | Détection de la map : machine à états (chargement → intro → partie → fin), mode raccourci, lecture des écrans de lobby et de fin, matcher OCR → clé `Realm/Map`. Ports `OcrEngine`, `FrameSource`. | `dbd-core` |
| `crates/ocr` (`dbd-ocr`) | PP-OCRv5 sur ONNX Runtime (`ort`, liaison statique), magasin de modèles (téléchargement, vérification, purge d'un modèle corrompu). Implémente `OcrEngine`. | `dbd-detector` |
| `crates/capture` (`dbd-capture`) | Capture de la fenêtre du jeu (`xcap`). Implémente `FrameSource`. | `dbd-detector` |
| `crates/services` (`dbd-services`) | E/S sans Tauri : client lobby (preuve de travail, sessions), synchro des maps (MD5, `.part` + rename, jamais de suppression sur catalogue vide), docs distantes (Markdown → HTML assaini), pages Stream Deck, écriture atomique, `safe_join`. | `dbd-core` |
| `app` | Shell Tauri : fenêtres, commandes, événements, services de longue durée. | tout |
| `ui` | Interface Leptos, compilée par trunk. Pages overlay/OBS en HTML/JS simples (`ui/overlay/`). | `dbd-core` |

L'architecture est hexagonale : le détecteur ne connaît ni l'OCR ni la capture concrets, et `dbd-services` ne connaît pas Tauri. Tout se teste sans fenêtre.

## Le backend possède l'état

Tout ce qui doit survivre à la fenêtre principale masquée dans la zone de notification vit dans le backend :

- le player (ce qu'affichent l'overlay et OBS) ;
- l'état du lobby et son polling ;
- la détection ;
- les raccourcis globaux.

L'UI lit des **instantanés** (`get_*`, `*_state`) et suit l'événement du même nom (`*-updated`). Elle n'envoie que des intentions. Upstream faisait l'inverse : la logique vivait dans le renderer, donc rien ne marchait fenêtre fermée.

`app/src/ctx.rs` (`Ctx`) porte chaque flux transverse une seule fois. Exemple, un choix de map :

1. `player.show` ;
2. rendu de l'overlay et d'OBS ;
3. partage au lobby, sauf si la map vient du lobby ;
4. le détecteur cède l'overlay, sauf si le choix vient de lui.

Ce flux est appelé indifféremment par les commandes, les raccourcis, le poller du lobby, les événements du détecteur, la zone de notification et les arguments `show-map=`.

Services (`app/src/`) :

| Module | Responsabilité |
|---|---|
| `settings_store` | Réglages typés + objet JSON brut (clés inconnues conservées), identité lobby jamais exposée à l'UI, écriture debouncée 250 ms (tmp + rename), `.bak` sur fichier corrompu, `flush` à la sortie. |
| `library` | Catalogue (maps synchronisées + perso), miniatures 480 px (JPEG si opaque, WebP sans perte sinon), import/suppression des maps perso. |
| `player` | Port de `player.js` + `applyMapChange` : courant, cache « réafficher », clé logique pour le changement de créateur, aperçu, positionnement. Toutes les opérations sont sérialisées par un verrou. |
| `overlay` | Fenêtres overlay (transparente, non activable, click-through, topmost réaffirmé chaque seconde) et OBS ; trames rejouées au chargement des pages. |
| `hotkeys` | Raccourcis système (réglages) et par map (`hotkeys.json`, format upstream) ; traduction des accélérateurs Electron vers `global-hotkey` ; diagnostic par raccourci (`invalid`, `unavailable`, `shadowed`, `inactive`). |
| `lobby` | Création, rejoindre, ouverture, départ, partage et application des choix des autres membres ; un verrou async sérialise opérations et polls. |
| `detection` | Possède le `MapDetector` ; traduit ses événements en `DetectionState`. |
| `updater` | Mise à jour signée (plugin Tauri, clé publique dans `tauri.conf.json`), lue sur les releases GitHub (`latest.json`), installée à la sortie ou à la demande. |
| `logs` | Tampon circulaire des 2 000 dernières lignes de journal, exporté avec le journal de débogage. |
| `tray`, `commands`, `images` | Zone de notification, commandes IPC, schéma `dbdimg`. |

## Fils d'exécution

- **Thread principal (boucle d'événements)** : callbacks de fenêtres, de la zone de notification et des raccourcis. Ils ne font que poster une tâche. Le player interroge les moniteurs et le plugin de raccourcis enregistre via le thread principal : aucun de ces callbacks ne les appelle directement.
- **Runtime tokio** : toutes les commandes sont `async`, donc aucune ne tourne sur le thread principal. On y trouve aussi les ponts `watch` → événements, l'écrivain des réglages, le poller du lobby, la consommation des événements du détecteur, le démarrage et la mise à jour.
- **Threads du détecteur** : boucle de détection et OCR. Les événements passent par un canal ; le sink ne rappelle jamais le détecteur.
- **Thread « topmost »** : réaffirme `HWND_TOPMOST` chaque seconde sous Windows.

## Démarrage

1. Enregistrement des raccourcis.
2. Synchro du catalogue de maps, avec progression `startup-updated`.
3. Rechargement des realms du détecteur.
4. Chargement du catalogue local.
5. Miniatures.
6. `ready`.
7. Démarrage de la détection si elle était active et qu'une langue de jeu est choisie.
8. Prise en compte des arguments `show-map=`.
9. Vérification de mise à jour.

## IPC

`crates/core/src/ipc.rs` est le contrat unique : noms de commandes et d'événements, DTO, `CommandError` à codes. L'UI et le backend compilent les mêmes types, donc un champ renommé casse la compilation plutôt que l'application.

Conventions du contrat :

- une commande prend au plus un argument, nommé `args` ;
- l'import d'une map perso passe en corps brut, avec l'en-tête `x-map-name` ;
- aucun texte destiné à l'utilisateur ne transite : l'UI localise à partir des codes.

## Images : schéma `dbdimg`

Les maps, miniatures, l'aperçu et les maps perso reçues du lobby sont servis par `dbdimg` :

- sous Windows, à `http://dbdimg.localhost/<kind>/<clé encodée>` ;
- ailleurs, à `dbdimg://localhost/<kind>/<clé encodée>`.

`kind` vaut `photo`, `custom`, `thumb` ou `cache`. Chaque chemin passe par `safe_join`, qui rejette `..`, les préfixes de lecteur et NUL. Les fichiers internes (`.md5cache.json*`, `*.part`) sont refusés et le type MIME est déduit des octets. Un paramètre `?v=` dérivé de la date de modification évite le cache après une resynchronisation.

## Sécurité

- **CSP stricte** : pas de script distant ; images limitées à `dbdimg` et aux hôtes GitHub des docs ; polices locales.
- **Capabilities par fenêtre** : manifeste de commandes dans `app/build.rs`. La fenêtre principale a toutes les commandes applicatives ; les pages overlay et OBS n'ont que `overlay_ready` et `overlay_report`, plus les événements et le déplacement de fenêtre.
- **Token du lobby** : il ne quitte jamais le backend. Il est masqué dans les `Debug` et les journaux, et absent du journal de débogage (liste blanche de réglages).
- **Entrées non fiables** :
  - les chemins de map reçus du lobby sont résolus contre le catalogue, jamais utilisés comme chemins de fichier ;
  - les images reçues sont décodées et validées ;
  - le HTML des docs est assaini (`ammonia`) ;
  - `open_external` n'accepte que http(s) ;
  - les valeurs des pages Stream Deck sont refusées si elles contiennent des caractères spéciaux du shell.
- **Aucun `unsafe`**, hormis l'FFI Win32 confinée à `app/src/win32.rs`.

## Construction

- `cargo build -p dbd-map-overlay` construit l'app ; `trunk build` (dans `ui/`) produit `ui/dist`.
- `cargo tauri dev` / `cargo tauri build` enchaînent les deux.
- Toolchain épinglée dans `rust-toolchain.toml` (composants et cible wasm32 compris).
- CI, releases et clé de signature : `docs/publication.md`.
- ONNX Runtime est lié statiquement. `DirectML.dll` est chargé en différé : il est importé mais jamais utilisé, puisque l'inférence reste sur le CPU.
- Le runtime C++ (`msvcp140*.dll`, `vcruntime140*.dll`) est installé à côté de l'exécutable. Un runtime système plus ancien que la chaîne qui a compilé ORT plante dans `std::mutex`, donc l'app ne s'appuie pas sur lui.
  - `app/build.rs` copie les DLL depuis le `VC\Redist` le plus récent dans `app/vcredist/` (ignoré par git).
  - Le dossier se trouve via `vswhere` ou `VCToolsRedistDir` ; `DBD_VCREDIST_DIR` force un autre dossier.
  - `tauri.windows.conf.json` les déclare comme ressources.
- Tests :
  - `cargo test --workspace` ;
  - les tests OCR sur fixtures lisent les modèles dans `target/ocr-models` et les captures upstream dans `../dbd-map-overlay-upstream/test/fixtures/map-detector` (variables `DBD_OCR_MODELS_DIR`, `DBD_FIXTURES_DIR`, `DBD_UPSTREAM_DIR`).
