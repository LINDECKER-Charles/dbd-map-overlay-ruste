# Spécification fonctionnelle UX — renderer upstream (DBD Map Overlay)

Source : `F:\Git\dbd-map-overlay-upstream` (`src/renderer/**`, `vite.config.mjs`, lectures ciblées de `src/core/preload.js`, `settings.js`, `overlay-position.js`, `src/shared/hotkeys-constants.js`). Libellés en anglais verbatim : l'UI upstream n'est PAS i18n (aucune chaîne ne passe par `src/i18n`, tout est en dur). Couleurs/styles Vuetify ignorés.

## 0. Architecture renderer

- 3 pages Vite (`vite.config.mjs`, root `src/renderer`, sortie `out/renderer`, target `chrome130`, `base './'`) : `index.html` (app Vue → `main/main.js`), `overlay.html`, `obs.html` (toutes deux → `overlay/overlay.js`). Alias : `@core`, `@shared`, `@images`. CJS partagés (`map-match.js`, `overlay-position.js`, `src/shared/*`) inclus via `commonjsOptions`. Pas de dev server (build --watch).
- CSP index : `default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data: dbd-img: https://raw.githubusercontent.com https://github.com https://*.githubusercontent.com; font-src 'self' data:; connect-src 'self'`. Overlay/OBS : idem sans les hôtes https. Aucune requête réseau depuis le renderer.
- Pont : `window.dbd = {invoke, send, on}` (preload, canaux en liste blanche ; `on` renvoie une fonction de désabonnement, sans l'event). `window.overlay = {onMapChange, onMapHide}` pour overlay/OBS.
- Pas de routeur : `ui.view` (`maps|lobby|custom|settings|faq|changelog|credits|privacy`) et `ui.settingsTab` (`general|overlay|hotkeys|detection|streamdeck`) ; transition fondu `out-in`. Aucun état de navigation persisté (démarre toujours sur `maps`/`general`).
- Thème unique sombre « fog » (`plugins/vuetify.js`), pas de bascule clair/sombre, pas de sélecteur de langue d'UI.

### Canaux IPC autorisés (preload)
- `invoke` : `app-info`, `get-displays`, `get-settings`, `set-setting`, `maps-sync`, `get-dir-photos`, `get-custom-photos`, `read-photo-data`, `read-custom-data`, `write-custom-data`, `delete-custom-data`, `docs-get`, `lobby-create`, `lobby-join`, `lobby-set-status`, `lobby-leave`, `lobby-set-map`, `lobby-get`, `lobby-custom-image`, `map-detector-status`, `map-detector-start-automatic`, `map-detector-stop-automatic`, `get-system-hotkeys`, `dialog:selectDirectory`, `streamdeck:create`, `logs:save`.
- `send` : `map-change`, `obs-open`, `set-mouse-drag`, `save-hotkeys`, `load-hotkeys`, `delete-hotkey`, `save-system-hotkey`, `reset-system-hotkey`.
- `on` : `settings-updated`, `update-message`, `maps-sync-progress`, `check-lobby-update`, `toggle-map`, `rotate-map`, `show-map-command`, `external-map-command`, `map-detector-clear`, `map-detector-model-status`, `map-detector-keybind-status`, `hotkey-pressed`, `hotkey-updated`, `system-hotkeys-updated`.

### Démarrage (`App.vue onMounted`)
1. `invoke('app-info')` (non bloquant) → `ui.info {version, platform, wayland}`.
2. `settings.init()` (`get-settings`) ; `ui.galleryCreator = settings.preferredCreator || ''`.
3. Écran de chargement actif, texte `Checking for map updates` ; abonnement `maps-sync-progress` (le texte reçu, si non vide, remplace le libellé) ; `await invoke('maps-sync')` (erreur → log seulement, on continue) ; désabonnement.
4. Texte `Loading maps` → `catalog.load()` (`get-dir-photos` + `get-custom-photos`).
5. Texte `Generating cache` puis `Generating cache (done/total)` → `catalog.buildThumbnails`.
6. Fin du chargement ; `hotkeys.load()` ; si `disableFaqPopup !== true` : snackbar `Map not showing over the game in fullscreen? Check the FAQ.` (neutre, 10 s).
Listeners enregistrés à l'import : `player.listen()`, `lobby.listen()`, `hotkeys.listen()`, `detection.listen()`, `dbd.on('update-message')` → snackbar neutre 5 s avec le message brut d'auto-update.

## 1. Cadre de l'application (App.vue)

### 1.1 Navigation latérale (rail 64 px, déployée à 240 px au survol, permanente)
- En-tête : logo + `DBD Map Overlay`.
- Principale : `Maps`, `Lobby`, `Custom maps`, `Settings`.
- Bas : `FAQ`, `Changelog`, `Credits`, `Privacy & Terms` (vues DocView), puis lien externe `Contribute` (→ `https://github.com/LucaFontanot/dbd-map-overlay/blob/master/CONTRIBUTE.md`, nouvelle fenêtre/navigateur).
- Sélection = `ui.view`.

### 1.2 Barre d'app (hauteur 60), de gauche à droite
- Titre de la vue (libellés ci-dessus) + puce `v<version>` (si `ui.info.version`).
- **NowShowing** : `<nom en gras> · <realm>` si `player.state.lastMap !== ''` ; sinon `No map on overlay` (atténué). Carte `base64` (lobby custom) : nom `Lobby custom map`, sans realm. Nom = `parseMapPath(lastMap).base`.
- **Interrupteur `Auto-detect`** + puce `BETA`. Valeur = `settings.mapDetection === true`. Changement → `detection.setEnabled(on)` ; erreur → snackbar erreur `Auto-detect: <message>`.
- Bouton `OBS`, tooltip `Open a window to capture in OBS` → `send('obs-open')` puis `player.refresh()` (ré-applique la map sans arrêter l'auto-détection).
- Bouton bascule : `Hide map` (œil barré, teinté) quand une map est affichée, tooltip `Hide the map from the overlay` ; `Show map` sinon, tooltip `Show the last map again`, désactivé si `player.state.lastMapCache` vide. → `player.toggle()`.

### 1.3 Écran de chargement (voile modal persistant, non annulable)
Logo, barre de progression indéterminée (jamais déterminée, même pendant `Generating cache (n/total)`), texte `ui.loading.text || 'Loading…'`. Utilisé seulement au démarrage (`withLoading(text, task)` existe dans `ui.js`, non utilisé dans le périmètre).

### 1.4 Snackbar global
Bas-droite, un seul à la fois (un nouveau remplace l'actuel), bouton fermer. `notify(text, color='surface-variant', timeout=5000)`. Couleurs utilisées : neutre, `info`, `warning`, `error`, `success`. Pas de file, d'action ni d'historique.

### 1.5 Aperçu overlay automatique
`previewWanted = ui.view==='settings' && ui.settingsTab==='overlay' && ui.pageVisible` ; watch → `player.startPreview()` / `stopPreview()` (voir §6.7). `ui.pageVisible` suit `visibilitychange` (fenêtre minimisée/tray ⇒ l'aperçu quitte l'overlay).

## 2. Écran Maps (`MapsView`)

But : galerie de toutes les maps locales (téléchargées + custom) ; un clic l'affiche sur l'overlay.

| Contrôle | Type / libellé | Effet |
|---|---|---|
| Recherche | champ texte, placeholder `Search maps or realms…`, loupe, effaçable, `autofocus` | debounce 120 ms → `catalog.search(query, creator)` |
| Créateur | select ; items `All creators` (`''`) + `catalog.state.creators` ; valeur = `ui.galleryCreator` | `player.onCreatorLayoutChanged(creator\|\|'')` : remappe l'overlay en cours vers le même Realm/Map chez ce créateur (`fallback:false`) ; n'écrit PAS `preferredCreator` |

Compteur : `<n> map|maps` + ` for “<query>”` si requête ; à droite `Click a map to put it on the overlay`.

Carte (`MapCard`) : vignette (ratio 1.333 ; spinner pendant chargement ; icône image cassée en erreur), nom sans extension (tronqué, `title` = nom complet), realm, créateur ; puce `On overlay` si `item.path === player.state.lastMap`. Clic → `player.sendMap(path, catalog.typeOf(path))` (pick utilisateur, propagé au lobby). Grille `auto-fill minmax(190px,1fr)`, gap 16. Pas de lightbox, favoris, tri utilisateur ni virtualisation.

États :
- Chargement : couvert par le voile de démarrage ; avant `catalog.state.loaded`, ni grille ni vide.
- Erreur de lecture : alerte `Could not read the local maps: <message>` au-dessus de la grille.
- Vide (`loaded`, 0 résultat) : icône, `No maps found`, sous-texte `Try another spelling or clear the creator filter.` si requête, sinon `Maps download on start; check your connection and restart the app.`
- Hors ligne : aucun état dédié (synchro en échec silencieux ; la galerie montre le cache disque ; cache vide ⇒ état vide ci-dessus).
- Première ouverture : la 1re synchro télécharge tout derrière le voile (texte de progression fourni par main).

## 3. Écran Lobby (`LobbyView`)

Titre `Lobby`, sous-titre `Share the overlay with friends: the map one of you picks shows up for everyone.`

**Non rejoint** :
- Section `Join a lobby` / `Ask the lobby creator for the code` : champ placeholder `Lobby code` (`type=password` par défaut, `inputmode=numeric`, bouton œil pour révéler) + bouton `Join` (submit ; `loading=lobby.busy` ; désactivé si code vide). Submit : `parseInt(code,10)` ; NaN → snackbar warning `Please enter a valid code` ; sinon `lobby.join(value)` → `invoke('lobby-join', code)` ; succès : champ vidé ; échec : snackbar erreur `Could not join the lobby. Check the code and try again.`
- Section `Create a lobby` / `Get a code to share with your team` + bouton `Create lobby` → `lobby.create()` → `invoke('lobby-create')` ; échec : snackbar erreur `Could not create the lobby. Try again later.`

**Rejoint** :
- Titre `Your lobby` (créateur) ou `Joined lobby` ; puce `Open` (succès) / `Closed to new players` (warning).
- Champ lecture seule `Lobby code` (masqué par défaut ; œil ; bouton copier → `navigator.clipboard.writeText` ; succès snackbar `Lobby code copied` (success, 2 s) ; échec `Could not copy the code`).
- Créateur seulement : `Close lobby` (si ouvert) ↔ `Open lobby` (si fermé) → `lobby.setOpen(open)` → `invoke('lobby-set-status', id, open)`.
- Tous : `Leave lobby` → `invoke('lobby-leave', id)`.
- Alerte info : `The map is checked every 15 seconds. Press <kbd>{hotkey check-lobby}</kbd> to check now, also in game.` (défaut `Ctrl + P`).

États : `busy` = spinners sur les boutons (les autres boutons ne sont pas désactivés). Pas d'état hors ligne/erreur persistant : les erreurs de poll vont seulement dans les logs. Pas de liste de joueurs, d'indicateur de dernier changeur, ni de persistance de session (`joined` en mémoire seule : perdu au redémarrage).

### Protocole / logique (`services/lobby.js`)
- `POLL_INTERVAL_MS = 15000`, `setInterval` démarré à l'entrée, arrêté au `leave`. `enter` : `state.{id=response.id, code=String(response.code), joined=true, creator, closed=false}` puis `checkUpdate()` immédiat.
- Tous les appels passent par `busy(task)` : `busy=true` ; exception → log `lobby::error`, retour `null` (⇒ échec) ; `finally` busy=false.
- Réponses : `lobby-create`/`lobby-join` → `{ok, id, code}` ; `lobby-set-status` → `{ok}` (`closed = !open`) ; `lobby-leave` → `{ok}` (reset `joined,id,code,creator,closed`, `remote.map=''`) ; `lobby-get` → `{ok, type:'standard'|'custom', map, rotation, map64hash, last_changer}` ; `lobby-custom-image` → `{ok, map: base64}`.
- `setMap(map, type)` (si joined) : `rotation = parseInt(settings.rotation,10)||0` ; `invoke('lobby-set-map', id, map, type, rotation)` ; met `remote.rotation = rotation`. Depuis un pick local : `''` ⇒ `('', 'standard')` (masquer) ; `custom` ⇒ `read-custom-data` → `bytesToBase64` (blocs de 0x8000) → `setMap(b64,'custom')` ; `standard` ⇒ chemin relatif tel quel. Les picks reçus du lobby (`api=false`) ne sont pas renvoyés.
- `checkUpdate()` :
  - `rotation` serveur → `normalizeRotation` (string→Number, arrondi, modulo 360 positif ; `null` si non fini ⇒ log `invalid-rotation`) ; si ≠ `remote.rotation` → `settings.set('rotation', r)`.
  - `type==='standard'` : ignore si `remote.map === data.map` ; marque `remote.map` avant tout `await` (polls concurrents) ; `await catalog.whenLoaded()` ; re-vérifie ; `''` ⇒ masque ; sinon `catalog.resolveLocalMapPath` (jamais de custom ; séparateurs normalisés) ; `null` ⇒ log `unknown-map`, ignoré ; sinon `player.sendMap(local,'standard',false)`.
  - `type==='custom'` : ignore si `remote.lastMapUser === data.last_changer` ou `remote.mapBase64Hash === data.map64hash` ; fetch `lobby-custom-image` ; réponse invalide ⇒ restaure le hash précédent (retry au prochain poll) ; sinon `player.sendMap(image.map,'base64',false)`.
  - Réponse non `ok` ⇒ log `lobby::checkUpdate::error`.
- Hotkey système `check-lobby` ⇒ main émet `check-lobby-update` ⇒ `checkUpdate()`.
- `remote.lastMapUser` n'est jamais assigné (reste `''`) ⇒ cette garde est inopérante. La rotation est le seul réglage synchronisé.

## 4. Écran Custom maps (`CustomMapsView`)

Titre `Custom maps`, sous-titre `Add your own images. They show up in the gallery under the “Custom” creator.`

Formulaire (submit) : `Map name` (texte, placeholder) ; `Choose an image` (file input, `accept="image/*"`, un fichier) ; bouton `Add map` (`loading=saving`, désactivé si nom ou fichier manquant). Mention : `By adding an image you agree to comply with the terms of service.`

Action `add` : `arrayBuffer` → `Uint8Array` ; `safeName = name.replace(/[/\\.]/g,' ').trim()` ; `invoke('write-custom-data', '<safeName>.png', bytes)` (main : nom `.png` sans séparateur, ≤ 20 Mo, parseable par image-size) ; `catalog.reload()` (customVersion++, thumbs custom invalidées, relecture, régénération) ; reset des champs ; snackbar `Custom map added` (success, 2,5 s). Erreur : log + snackbar `Could not add the image: is it a valid picture?`. Toujours enregistré sous `.png` quel que soit le format source ; un nom existant est écrasé silencieusement ; un nom vide après nettoyage (ex. `..`) donnerait `.png`.

Liste : grille `auto-fill minmax(200px,1fr)` ; carte = vignette (`catalog.thumbUrl(path,'custom')`), nom sans extension (tronqué), bouton supprimer (corbeille). Pas d'action « afficher » ici (on choisit dans Maps, créateur `Custom`). Vide : icône + `No custom maps yet`.

Dialogue de suppression : titre `Delete “<nom>”?`, texte `The image is removed from this computer.`, boutons `Cancel` / `Delete` → `invoke('delete-custom-data', path)` puis `catalog.reload()` ; erreur : snackbar `Could not delete the image`.

Aucune validation UI de taille/format ; refus de main = message générique. Pas de renommage, d'aperçu avant import, ni de drag & drop.

## 5. Écran Settings (`SettingsView`)

Titre `Settings`, sous-titre `Changes are saved right away.` Onglets (`ui.settingsTab`, en mémoire) : `General`, `Overlay`, `Hotkeys`, `Detection`, `Stream Deck`. Écriture : `settings.set(key, value)` → `invoke('set-setting', key, value)` (une clé ; main valide via `RENDERER_WRITABLE`, renvoie l'objet complet ; mise à jour locale optimiste, sans rollback en cas d'échec). Échec d'écriture → snackbar erreur `Could not save the setting` (General, Detection, Overlay).

Clés écrivables et validations (main) : `size` 50–500 ; `position` ∈ {1,2,3,4} ; `opacity` 0.1–1 ; `draggable`, `hideOverlay`, `minimizeToTray`, `disableFaqPopup`, `mapDetection`, `detectInCustoms`, `endgameDetection` (booléens) ; `rotation` fini, 0 ≤ v < 360 ; `monitor` entier ≥ 0 ; `glideX`/`glideY` pourcentage ou null ; `ocrLanguage`, `preferredCreator` (chaîne courte) ; `detectionMode` ∈ {automatic, keybind}. Défauts : size 250, position 1, opacity 0.5, draggable false, hideOverlay false, minimizeToTray false, disableFaqPopup false, rotation 0, monitor 0, glideX/Y null, mapDetection false, ocrLanguage `all`, preferredCreator `''`, detectInCustoms true, endgameDetection false, detectionMode `automatic`. Non modifiables côté renderer : `token`, `id`, `overlayX/Y`, accélérateurs de hotkeys.

### 5.1 General
- Interrupteur `Minimize to tray` — `Closing or minimizing the window keeps the app running in the system tray.` → `minimizeToTray` (`=== true`).
- Interrupteur `Hide the FAQ tip on start` — `The reminder about fullscreen mode shown when the app opens.` → `disableFaqPopup`.
- Bouton `Download` — `Debug log` / `Saved to your Downloads folder. Attach it when reporting a problem. It never contains your lobby token.` → `invoke('logs:save', logs.join('\n'))` (log renderer : tampon circulaire 2000 entrées, 500 car. max/entrée, format `[DEBUG] <ISO> - …`, tronqué avec `... [truncated N chars]`) ; main écrit dans Téléchargements et révèle le fichier ; snackbar `Debug log saved to <chemin>` ; erreur `Could not save the debug log`.
Pas de langue d'UI, de thème, de démarrage auto ni de mise à jour manuelle.

### 5.2 Overlay
Alerte info : `While this tab is open the overlay shows a preview image, so you can see every change live.`
- `Monitor` : select (items `get-displays` → `{index,label}` ; défaut `[{index:0,label:'Primary monitor'}]` conservé si l'appel échoue ; libellé main : `display.label || "Display N (WxH @ FHz)"` en pixels physiques) → `saveNow('monitor', index)`.
- `Rotation` : boutons exclusifs `0°` `90°` `180°` `270°` (obligatoire) → `saveNow('rotation', deg)` ; se met aussi à jour quand `rotation` change ailleurs (hotkey, lobby) ; valeur stockée arrondie au quart de tour.
- `Size` `<n> px` : slider 50–500, pas 50, graduations.
- `Opacity` `<n>%` : slider 0.1–1, pas 0.1.
- Section `Position` :
  - `Corner` : select `Top left`(1) / `Top right`(2) / `Bottom left`(3) / `Bottom right`(4), désactivé si `draggable` ; change → écrit `position`, recale `glideX/glideY` sur le preset (TL 0/0, TR 100/0, BL 0/100, BR 100/100, `presetToGlide`), `player.refresh()`.
  - Bouton `Snap to the selected corner` (désactivé si `draggable`) : réécrit glideX/Y au preset, refresh.
  - `Horizontal <n>%`, `Vertical <n>%` : sliders 0–100 pas 1, désactivés si `draggable` ; légende `0 is the left/top edge of the screen, 100 the right/bottom edge.` Un glide sauvegardé `0` est une vraie position ; `null` ⇒ suit le preset du coin.
  - Sliders (size, opacity, glideX/Y) : pendant le glissement, écriture au plus toutes les 60 ms (valeur en attente + timer, puis `write` + `player.refresh()`) ; à la fin du glissement : annule le timer, écrit la valeur finale (`saveNow`).
  - `saveNow(key,value)` : écrit puis `player.refresh({lobby: key==='rotation'})` (seule la rotation est poussée au lobby).
- Interrupteurs :
  - `Hide the overlay` — `Maps still reach the OBS window and the lobby.` → `hideOverlay` puis refresh (main envoie un payload vide).
  - `Drag the overlay with the mouse` — `Replaces the corner and sliders with a position you drag yourself.` → `draggable` ; désactivé pendant un positionnement ⇒ `player.setPositioning(false)` ; refresh.
- Panneau dépliable si `draggable` : alerte warning si `ui.info.wayland` : `Your session runs on Wayland, where dragging the overlay does not work. Turn this off and use the sliders.` ; bouton `Set position` ↔ `Stop setting position` → `player.setPositioning(!on)` → `send('set-mouse-drag', on)` ; texte `Show any map, press “Set position”, drag the overlay where you want it, then press “Stop setting position”.` ; avertissement `Leaving it on makes the overlay catch the mouse while you play.` Position glissée stockée par main (`overlayX/Y`, non lisible côté UI).
- Les valeurs de l'onglet sont initialisées une fois au montage depuis `settings` (resynchro seulement pour `rotation`).
- Contraintes main à connaître : fenêtre = boîte englobante exacte de l'image tournée ; `layout {box, align}` envoyé à la page overlay (§8).

### 5.3 Hotkeys
- Tableau `App hotkeys` / `Work everywhere, also while the game has focus.` ; colonnes `Action`, `Keys`, (actions). Une ligne par `SYSTEM_HOTKEY_DEFS` :

| id | Description affichée | Défaut | Réglage |
|---|---|---|---|
| `check-lobby` | `Reload Map when in a Lobby` | `CommandOrControl+P` (`Ctrl + P`) | `hotkeyCheckLobby` |
| `toggle-map` | `Hide currently open Map` | `CommandOrControl+H` | `hotkeyToggleMap` |
| `rotate-map` | `Rotate Map by 90 degrees` | `CommandOrControl+R` | `hotkeyRotateMap` |
| `detect-map` | `Detect map now (keybind detection mode)` | `F8` | `hotkeyDetectMap` |

  Boutons par ligne : `Change` (ouvre HotkeyDialog) et `Reset` (désactivé si égal au défaut) → `send('reset-system-hotkey', {actionId})`.
- Tableau `Map hotkeys` / `Show a specific map with a key combination.` + bouton `Add hotkey` ; colonnes `Keys | Map | Creator | (supprimer)` alimentées par `hotkeys.state.maps` (accelerator → `{id, mapKey}`) ; `Map` = `parseMapPath(mapKey).base`. Corbeille → `send('delete-hotkey', id)`. Vide : `No map hotkeys yet`.
- Retour : main rediffuse `hotkey-updated` (maps) et `system-hotkeys-updated` (système) ; aucun message d'erreur côté UI (conflit/refus invisible).
- Effets renderer : `toggle-map` → `player.toggle()`, `rotate-map` → `player.rotate()`, `check-lobby-update` → `lobby.checkUpdate()`, `hotkey-pressed(key)` → pick de `catalog.lookup(key)`.

**HotkeyDialog** (modal, 520 px) :
- Titre : `Change hotkey: <description>` (système) ou `New map hotkey`.
- Zone `Key combination` : focusable (`tabindex=0`), focus auto à l'ouverture ; texte `Click here, then press the keys` (hors focus) / `Press the keys…` (focus) ; chaque `keydown` est `preventDefault` et remplace le combo. `keyEventToDisplay` : modificateurs dans l'ordre `Ctrl`, `Meta`, `Alt`, `Shift`, puis la touche (1 caractère → majuscule ; sinon `e.key` brut : `F8`, `ArrowUp`…) ; joints par ` + ` ; modificateurs seuls ⇒ `Ctrl + ` (invalide).
- Nouvelle map : `Creator` (select, placeholder `Select a creator`, défaut = dernier choisi ou 1er créateur) et `Map` (autocomplete, placeholder `Search a map`, désactivé sans créateur, `No maps for this creator`, items = nom sans extension + realm en sous-titre, valeur `Creator/Realm/MapFile`). Changer de créateur remet la map à null.
- Validation : `canSave` = combo complet (non vide, ne finit pas par `+ `, dernier segment non modificateur) ET (action système OU map choisie). Boutons `Cancel` / `Save hotkey`.
- Sauvegarde : map → `send('save-hotkeys', {hotkey: display.replace(/\s*\+\s*/g,'+'), mapkey})` ; système → `send('save-system-hotkey', {actionId, accelerator: displayToAccelerator(display)})` (`Ctrl`/`Cmd` → `CommandOrControl`). Fermeture immédiate sans confirmation.
- `acceleratorToDisplay` : `CommandOrControl`→`Ctrl`, `Command`→`Cmd`, `Control`→`Ctrl`, `+`→` + `. `Meta` n'est pas converti.
- Limites : pas de détection de doublon/conflit côté UI ; la capture avale aussi Échap/Tab (fermeture par `Cancel`/clic extérieur).

### 5.4 Detection
- Alerte info : `Use Borderless or Windowed mode. In Exclusive Fullscreen, Windows stops rendering the game while you're tabbed out, so a loading screen that happens while you're alt-tabbed is missed.`
- `Game language` : select (`All languages (slow)` = `all`, puis `OCR_LANGUAGES`) ; légende `A single language is faster. Its model (about 10 MB) downloads the first time detection runs.` → `detection.setLanguage(lang)` (erreur : snackbar `Auto-detect: <msg>`).
- `Preferred map creator` : select `Any creator` (`''`) + créateurs ; légende `Detected maps use this creator's images when available.` → écrit `preferredCreator`, aligne `ui.galleryCreator`, `player.onCreatorLayoutChanged`.
- `Detection mode` : select `Automatic (watches the screen)` (`automatic`) / `Keybind (press a key to detect)` (`keybind`) → `detection.setMode`. Légende :
  - keybind : `Nothing runs in the background. Press <kbd>{detect-map}</kbd> while the map name is on screen at the start of the match (change it in Hotkeys). Pick a key the game doesn't use: the app takes it over. Needs the Auto-detect switch in the top bar to be on.`
  - automatic : `Watches the screen for loading screens and reads the map name on its own. Try keybind mode if you notice lag spikes during matches.`
- Alerte warning (keybind et auto-detect off) : titre `Auto-detect is off`, `The detect key does nothing until you turn on the Auto-detect switch in the top bar.` + bouton `Turn on` → `detection.setEnabled(true)`.
- Alerte de statut du modèle OCR (si `detection.state.modelStatus`) : titre `Downloading OCR model` (info) / `OCR ready` (success, disparaît après 4 s) / `Detection problem` (error) ; corps = `status.message` ; si `code==='OCR_NATIVE_LOAD_FAILED'` et plateforme `win32` : lien `Download the Microsoft Visual C++ Redistributable (x64)` → `https://aka.ms/vs/17/release/vc_redist.x64.exe`. Codes main possibles : `OCR_NATIVE_LOAD_FAILED`, `OCR_MODEL_DOWNLOAD_FAILED`, `OCR_MODEL_CORRUPT`, `OCR_WORKER_FAILED`, `OCR_ERROR`. Pas de barre de progression.
- Visibles seulement en mode `automatic` : interrupteur `Detect maps in custom matches` (`detectInCustoms !== false`) — `When off, bot matches and private lobbies are skipped.` ; interrupteur `Detect the end of the match` (`endgameDetection === true`) — `Hides the map when the match ends. Off: the map stays until the next match replaces it. Can misfire mid-match in dark scenes.`
- Changement de langue/mode ⇒ redémarre le détecteur s'il tourne (`map-detector-status` → stop → start).

### 5.5 Stream Deck
- Alerte info : `Works with Stream Controller, a Linux app for Stream Decks. For other setups use the command line support.` (liens `https://github.com/StreamController/StreamController` et `https://github.com/LucaFontanot/dbd-map-overlay?tab=readme-ov-file#command-line-usage`).
- `Stream Controller installation` : radios `Flatpak (written to its data folder)` (`flatpak`, défaut) / `Choose the output folder myself` (`system`).
- `Buttons on your deck` : nombre (min 4, max 64, défaut 6, `v-model.number`) ; `Creator` : select (placeholder `Select a creator`) ; `Command prefix` : texte (défaut `dbd-map-tool`) ; `Output folder` (si `system`) : champ lecture seule `No folder selected` + bouton `Browse` → `invoke('dialog:selectDirectory')` (`{canceled, filePaths}`).
- Alerte : `Install the Font Awesome icon pack in Stream Controller, otherwise the navigation icons are missing.`
- Bouton `Create configs` (`loading` ; désactivé sans créateur ou, en `system`, sans dossier) → `invoke('streamdeck:create', {installType, outputDir, buttonCount, commandPrefix, creator, realms})`, `realms` = copie JSON de `mapDictionary[creator]` ; succès : snackbar `Created <pages> Stream Controller pages` (success) ; erreur : message débarrassé du préfixe `Error invoking remote method '…': (Error: )` (error, 8 s).
- Valeurs non persistées (réinitialisées au remontage de l'onglet).

## 6. Services

### 6.1 `catalog.js`
- État réactif : `loaded`, `loadError`, `mapDictionary {Creator→Realm→[fichiers]}`, `creators`, `customMaps`, `customVersion`.
- `normalizePhotoKey(p)` : `\`→`/`, supprime les `/` initiaux.
- `load()` : `get-dir-photos` + `get-custom-photos` en parallèle ; custom d'abord ; `parseMapPath(path)` → `{creator, realm, map}` (chemins < 3 segments = Custom/Custom/x) ; construit `dictionary` et `lookup["Creator/Realm/Map"] = path` ; `customPaths` ; erreur → `loadError`, mais `loaded=true` et `whenLoaded()` toujours résolu (aucune attente infinie).
- `whenLoaded()`, `reload()` (customVersion++, drop des thumbs custom, load, buildThumbnails), `lookup(key)`, `typeOf(path)` (`custom`|`standard`), `findClosestMapMatch(key, creatorOverride, opts)` (créateur par défaut = `settings.preferredCreator`), `resolveLocalMapPath(path)` (serveur→local, ignore custom).
- **Miniatures** : `THUMB_SIZE = 480` (plus grand côté), `THUMB_WORKERS = 4`. `makeThumbnail` : `read-custom-data`/`read-photo-data` → `createImageBitmap(new Blob([bytes]))` → si scale<1 : `createImageBitmap` avec `resizeWidth/resizeHeight` arrondis (≥1), `resizeQuality:'high'` → `OffscreenCanvas` → `convertToBlob({type:'image/webp', quality:0.82})` → `URL.createObjectURL`. File d'attente partagée par 4 workers ; échec = log `catalog::thumbnail::error`, pas d'entrée (repli plein format) ; callback `(done,total)`. Purge (`revokeObjectURL`) des fichiers disparus. `thumbUrl(path,type)` = miniature ou `imageUrl`. `imageUrl` : `dbd-img://<photo|custom>/<segments encodeURIComponent>` ; custom suffixé `?v=<customVersion>`.
- **`search(name='', creator='')`** :
  - filtre créateur : `creator.toLowerCase()` inclus dans le nom du créateur (sous-chaîne) ;
  - `queryTokens = foldName(name).split(' ')` ; sans token ⇒ tout, dans l'ordre d'insertion (créateurs → realms → maps) ;
  - direct (score 0) : `foldName(mapName + ' ' + realm).includes(foldName(name))` ;
  - sinon flou : candidats = tokens de `parseMapPath(mapName).base || mapName` + tokens du realm. Pour chaque token de requête : refus si longueur < 2 ; meilleure distance sur les candidats : 0 si égal ; 1 si préfixe (`ct.length>=3` et `ct.startsWith(qt)`, ou `qt.length>=3` et `qt.startsWith(ct)`) ; sinon `levenshtein` accepté si `d <= max(2, floor(max(len(qt),len(ct))*0.3))` ; aucun candidat ⇒ map exclue. Score = somme des distances ;
  - tri stable croissant (directs en tête puis flous) ; sortie `{creator, realm, name, path}`. Résultats directs et flous ne sont pas distingués dans l'UI.
- `foldName`, `levenshtein`, `parseMapPath`, `findClosestMapMatch`, `logicalMapKeyFromPath` viennent de `src/core/map-match.js` (source unique).

### 6.2 `player.js`
- État : `lastMap` (chemin, base64 ou `''` = masquée), `lastMapCache` (dernière map non vide), `lastMapType` (`default|standard|custom|base64`), `lastLogicalMapKey` (Realm/Map anglais), `previewActive`, `settingPosition`.
- `current()` : `null` si aucune map ; `Lobby custom map` pour base64 ; sinon `{name: base, realm, creator}`.
- `sendMap(map, type, api=true, fromDetector=false)` : coupe le positionnement ; si `map!==''` met à jour `lastMapCache` et (hors détecteur) `lastLogicalMapKey` depuis le chemin ; `type===''` ⇒ retourne `false` sans rien faire ; sinon `lastMap/lastMapType`, `send('map-change', map, {fromDetector})` ; aperçu actif ⇒ ré-affiche l'aperçu par-dessus ; si `api` : `''`→`lobby.setMap('', 'standard')`, `custom`→base64 du fichier, `standard`→chemin. `fromDetector=true` = ré-application (le détecteur reste actif) ; `false` = pick utilisateur (le détecteur cède).
- `toggle()` : masquée ⇒ ré-envoie `lastMapCache` (api=true, fromDetector=true) ; sinon envoie `''`.
- `refresh({lobby})` : aperçu actif ⇒ renvoie l'aperçu ; sinon ré-envoie la map courante (`api=lobby`, `fromDetector=true`).
- `rotate()` : `(rotation+90)%360`, `settings.set('rotation')`, ré-envoie la map courante (ou le cache si masquée) avec `api=true`.
- `startPreview/stopPreview` : voir §6.7 ; `stopPreview` renvoie `map-change(lastMap||'', {preview:true})`.
- `setPositioning(on)` : `state.settingPosition`, `send('set-mouse-drag', on)`.
- `onCreatorLayoutChanged(creator)` : identité = `lastLogicalMapKey || logicalMapKeyFromPath(lastMap) || …(lastMapCache)` ; `findClosestMapMatch(identity, creator, {fallback:false})` ; aucun ⇒ log `no-layout` ; overlay masquée ⇒ retarget du cache ; chemin inchangé ⇒ rien ; sinon `sendMap(newPath, typeOf, true, true)`.
- `listen()` :
  - `show-map-command(key)` (détecteur) : attend le catalogue, `findClosestMapMatch(key)`, mémorise `lastLogicalMapKey=key`, log `show-map-command::creator-fallback` (`"<key>" has no <preferred> copy locally; showing <resolvedCreator> (<path>)`) si le créateur résolu ≠ `preferredCreator` (insensible à la casse), puis `sendMap(path,type,true,true)`. Aucun retour visible (logs) ; sans match : log `show-map-command::no-match`.
  - `external-map-command(key)` (Stream Deck / `show-map=`) : `lookup(key) || findClosestMapMatch(key)` ; `sendMap(...,true,false)` (prend la main sur le détecteur).
  - `hotkey-pressed(key)` : `lookup(key)` ; `sendMap(path,type)` (pick utilisateur).
  - `map-detector-clear(reason)` : log, `lastLogicalMapKey=''`, `sendMap('', lastMapType||'standard', true, true)`.
  - `toggle-map` → `toggle()` ; `rotate-map` → `rotate()`.

### 6.3 `detection.js`
- État : `modelStatus {state:'downloading'|'ready'|'error', code?, message}`, `languageDialog`.
- `listen()` : `map-detector-model-status` (efface le timer ; `ready` ⇒ `null` après 4 s) ; `map-detector-keybind-status {state, reason}` : `scanning` ⇒ snackbar `Detecting map…` (info, 3 s) ; `not-found` ⇒ snackbar `No map detected: <reason ou "no map title seen">` (warning, 5 s) ; `matched` ⇒ pas de retour direct (la map arrive par `show-map-command`).
- `mode` (`keybind` si `detectionMode==='keybind'`, sinon `automatic`), `enabled` (`mapDetection===true`).
- `setEnabled(on)` : on ⇒ si `ocrLanguage` (défaut `all`) vaut `all` ⇒ ouvre la **LanguageDialog** et s'arrête sans activer ; sinon `set mapDetection true` + `invoke('map-detector-start-automatic')` ; off ⇒ `set false` + `invoke('map-detector-stop-automatic')`. L'interrupteur reflète `settings.mapDetection` (reste donc off si la langue bloque).
- `setLanguage(lang)` : écrit `ocrLanguage` ; si `lang !== 'all'`, `mapDetection===true` et détecteur non démarré (`map-detector-status` faux) ⇒ démarre ; sinon redémarre si actif.
- `confirmLanguage(lang)` : ferme le dialogue, écrit la langue, `mapDetection=true`, démarre.
- `setMode(mode)` : écrit puis redémarre si actif. Le mode keybind exige l'interrupteur global activé.

**LanguageDialog** : titre `Game language required` ; `Pick the language Dead by Daylight runs in. Reading a single language is faster and more accurate than trying all of them.` ; select `Game language` (`OCR_LANGUAGES`, défaut local `eng`, non pré-rempli depuis le réglage) ; `Cancel` / `Save & enable detection`.

`OCR_LANGUAGES` (valeurs = codes tesseract historiques) : `eng` English, `deu` German, `fra` French, `spa` Spanish, `ita` Italian, `por` Portuguese, `rus` Russian, `pol` Polish, `tur` Turkish, `jpn` Japanese, `kor` Korean, `chi_sim` Chinese Simplified, `chi_tra` Chinese Traditional, `tha` Thai.

### 6.4 `hotkeys.js`
État : `maps {accelerator → {id, mapKey}}`, `system {actionId → accelerator}`. `listen()` : `hotkey-updated`, `system-hotkeys-updated`. `load()` : `send('load-hotkeys')` + `invoke('get-system-hotkeys')` (erreur ⇒ `{}`). `systemAccelerator(id)` = valeur ou défaut. Voir §5.3 pour save/reset/remove.

### 6.5 `settings.js`
Store `{values, loaded}` ; `settings-updated` (objet complet sans token) remplace `values` ; `init()` à promesse unique ; `get(key)` = `values[key] ?? null` (comparer avec `=== true` / `!== false`) ; `set(key,value)` optimiste puis `set-setting`.

### 6.6 `ui.js`, `logger.js`, `markdown.js`, `bridge.js`, `constants.js`
- `ui` : `view`, `settingsTab`, `galleryCreator`, `loading {active,text}`, `snackbar`, `info`, `pageVisible` ; `notify`, `withLoading`.
- `logger` : `debugLog` (console.debug + tampon) ; `saveLogs()`.
- `markdown.renderMarkdown` : `marked.parse` puis DOMPurify ; hook : tout `<a href>` reçoit `target=_blank` et `rel="noopener noreferrer"` ; attribut `style` interdit. Seul `v-html` de l'app.
- `bridge.dbd = window.dbd`. `constants` : `OCR_LANGUAGES`, `CONTRIBUTE_URL`, `VC_REDIST_URL = https://aka.ms/vs/17/release/vc_redist.x64.exe`, `STREAM_CONTROLLER_URL`, `CLI_DOCS_URL`.

### 6.7 `overlay-preview.js`
Image d'exemple 900×900 dessinée une fois sur canvas puis mise en cache en base64 PNG (sans préfixe data:) : dégradé radial `#1d222e`→`#0c0e14`, grille de points tous les 30 px, cadre 3 px (marge 20), filigrane diagonal `PREVIEW`, icône de l'app 520 px (facultative), texte `DBD Map Overlay` (Georgia gras 90 px). Envoyée via `send('map-change', base64, {preview:true})` (le drapeau `preview` évite d'écraser OBS). Actif seulement tant que l'onglet Overlay est visible (§1.5) ; une map arrivant pendant l'aperçu (détecteur, lobby) est mémorisée mais recouverte par l'aperçu ; à la sortie l'overlay retrouve `lastMap`.

## 7. DocView (FAQ, Changelog, Credits, Privacy & Terms)
Titre = libellé de la vue ; sous-titre `Fetched from the project's GitHub repository`. Contenu = `invoke('docs-get', name)` (`faq|changelog|credits|privacy` ; markdown GitHub raw master via main, cache 10 min) → `renderMarkdown` → `v-html`. États : chargement = squelette de 3 paragraphes ; erreur = alerte `Could not load this page. Check your connection and try again.` (pas de bouton réessayer ; la requête est relancée seulement quand `name` change) ; pas d'état vide. Credits affiche en plus le logo. Liens ouverts dans le navigateur système. Hors ligne ⇒ erreur (hors cache 10 min côté main).

## 8. Pages Overlay / OBS (`overlay.js`)
- `overlay.html` : `<body class="overlay"><div id="frame"><img id="map"></div>` ; `obs.html` : `<body class="obs"><img id="map">` (fond chroma `#00ff00`, pas de `#frame`).
- `window.overlay.onMapChange(bytes, size, opacity, draggable, rotation, layout)` (OBS ne reçoit que `bytes, size`) :
  1. Révoque l'ancienne `ObjectURL`.
  2. `bytes` vide/absent ⇒ `img.hidden = true` (masquage / `hideOverlay`) ; sinon `Blob(bytes)` → `URL.createObjectURL` → `img.src`, `hidden=false`. Les octets arrivent bruts (`Uint8Array`), pas en base64.
  3. `img.style.width = <size>px` ; `opacity` appliquée si défini ; `transform: rotate(<rotation||0>deg)`.
  4. Overlay uniquement et si `layout` : `#frame` = `layout.box.width × height` px ; `body.justifyContent` = `FLEX[layout.align.x]`, `alignItems` = `FLEX[layout.align.y]`, `FLEX = {start:'flex-start', center:'center', end:'flex-end'}` (repli `center`). Règle main : glide ≤ 0 ⇒ `start`, ≥ 100 ⇒ `end`, sinon/glissé ⇒ `center`.
  5. `body.style.webkitAppRegion = draggable ? 'drag' : 'no-drag'`.
- `window.overlay.onMapHide(hide)` ⇒ `img.hidden = true`.
- CSS : `* {margin:0}`, scrollbars masquées, `body.overlay` plein viewport en flex centré `overflow:hidden`, `#frame` flex centré non rétractable, `#map[hidden]` ⇒ `display:none`. Rotation autour du centre de l'image ; la fenêtre est dimensionnée sur la boîte englobante tournée.
- Pas d'interaction (hors drag), de libellé, d'état d'erreur ni de chargement (image cassée non gérée, pas de `onerror`).

## 9. Parcours

1. **Choisir une map** : Maps → (option) recherche (filtre 120 ms, flou) et/ou créateur → clic sur une carte → `map-change` ; puce `On overlay`, NowShowing, `Hide map` actif ; en lobby, propagation (custom envoyée en base64).
2. **Afficher/masquer** : bouton `Hide map`/`Show map` ou `Ctrl+H` ; masquée = payload vide ; `Show map` rejoue `lastMapCache`. Réglage `Hide the overlay` masque l'overlay mais OBS et lobby continuent.
3. **Auto-détection** : interrupteur `Auto-detect` (BETA) ; langue `all` ⇒ LanguageDialog (`Save & enable detection`) ; le premier lancement télécharge le modèle (alerte `Downloading OCR model` visible seulement dans Settings → Detection) ; mode automatique = détecteur de fond → `show-map-command` ; mode keybind (`F8`) ⇒ snackbars `Detecting map…` puis éventuellement `No map detected: …` ; fin de match ⇒ `map-detector-clear` si `endgameDetection` ; un pick utilisateur prend la main ; changer de créateur mid-match remappe sans arrêter le détecteur.
4. **Import map perso** : Custom maps → nom + image → `Add map` → catalogue sous Creator `Custom` / Realm `Custom` (visible dans Maps, filtre créateur et hotkeys) → clic pour afficher ; suppression avec confirmation.
5. **Lobby** : créer → code masqué → copier/partager → les autres `Join` ; polling 15 s + `Ctrl+P` ; map/rotation d'un membre appliquées aux autres ; créateur ouvre/ferme ; `Leave lobby`.
6. **Réglages overlay** : Settings → Overlay (aperçu automatique sur l'overlay) → moniteur, rotation (aussi `Ctrl+R`), taille, opacité, coin + glissières, ou mode glisser (`Set position` / `Stop setting position`) ; tout est enregistré immédiatement.
7. **Hotkeys** : Settings → Hotkeys → `Change`/`Add hotkey` → dialogue de capture → `Save hotkey`.
8. **Stream Deck** : Settings → Stream Deck → type d'install, boutons, créateur, préfixe, dossier → `Create configs`.
9. **OBS** : bouton `OBS` ouvre une fenêtre séparée (fond vert chroma) à capturer ; elle rejoue la dernière map.
10. **Langue** : uniquement la langue du jeu pour l'OCR (Detection → `Game language`). Pas de langue d'interface.

## 10. Points UX faibles / opportunités

Frictions :
- Aucune i18n d'interface alors que 15 fichiers `src/i18n` existent dans le dépôt ; libellés en dur en anglais.
- Navigation non persistée (retour toujours sur Maps/General) ; pas de raccourcis clavier d'app (hors globaux) ; accessibilité (aria, focus) non explicitée dans les composants lus.
- Barre d'app dense (détection BETA, OBS, Hide/Show, NowShowing) ; aucun comportement responsive défini.
- Auto-detect : l'interrupteur reste off quand la langue est `all` (le dialogue s'ouvre, pas d'état « en attente ») ; aucun indicateur global d'état (veille / recherche / modèle en téléchargement / erreur) hors Settings → Detection ; une erreur de modèle est invisible depuis les autres vues.
- Décisions du détecteur (map trouvée, repli de créateur, absence de match, raison de `map-detector-clear`) uniquement dans les logs : pas de toast « Map detected », pas de confirmation du créateur utilisé, pas d'action « mauvaise map ? corriger ».
- Mode keybind : feedback seulement par snackbars ; `matched` sans retour ; F8 capturée globalement (avertissement textuel seul).
- Galerie : pas de tri, favoris/récents, regroupement par realm, aperçu agrandi ; résultats flous (« did you mean ») non distingués ; pas de virtualisation (225+ cartes) ; compteur sans état de synchro.
- Recherche : filtre créateur par sous-chaîne ; tokens d'un caractère ignorés en flou ; le filtre créateur de la galerie remappe l'overlay en direct (effet de bord non annoncé) ; deux filtres créateur (galerie / préféré) aux sémantiques différentes.
- Synchro / hors ligne : pas d'état dédié, de bouton « relancer la synchro », de barre déterminée ni de badge hors ligne ; échec silencieux (message seulement si galerie vide).
- Lobby : code masqué dans le champ de saisie (type password) ; pas de liste de membres, de dernier changeur, d'indicateur de connexion/erreur serveur, de reprise de session ; erreurs de poll invisibles ; `busy` ne désactive pas les autres boutons ; garde `remote.lastMapUser` inopérante.
- Custom maps : tout enregistré en `.png` quel que soit le format ; écrasement silencieux ; nom vide non validé ; pas d'aperçu avant import, de drag & drop, de renommage, ni d'action « afficher » depuis l'écran ; erreur unique générique ; l'avertissement de conditions n'est pas un consentement explicite.
- Hotkeys : pas de retour sur conflit/refus ; Échap/Tab piégés dans la capture ; `Meta` non converti ; dialogue fermé sans confirmation.
- Settings : pas de réinitialisation globale ; slider `Size` au pas de 50 px (grossier) ; valeurs de l'onglet Overlay non resynchronisées (hors rotation) ; échecs d'écriture sans rollback visuel ; Stream Deck ne mémorise rien et n'est pertinent que sous Linux (non masqué selon la plateforme), nombre de boutons non borné par l'UI.
- Aperçu overlay : limité à l'onglet Overlay ; le mode glisser exige d'afficher une map réelle.
- DocView : pas de bouton réessayer, de sommaire ni de recherche ; contenu non versionné avec l'app (GitHub master).
- Overlay/OBS : image cassée non gérée ; la fenêtre OBS n'expose ni taille ni fond configurables.
- Nommage : « Creator » désigne à la fois les artistes et la section `Custom`.

Opportunités :
- Centre d'état unique (puce de barre) : détection (off/veille/scan/modèle en téléchargement/erreur), synchro (dernière date, nombre de maps), lobby (code, connexion).
- Toasts d'événement pour la détection avec action « changer de créateur / corriger ».
- Progression déterminée pour synchro/miniatures (les compteurs existent déjà) ; réessai de synchro ; badge hors ligne.
- Galerie : récents/favoris, regroupement par realm, aperçu agrandi, résultats flous signalés, état vide enrichi, focus clavier sur la recherche.
- Assistant de première ouverture (langue du jeu, créateur préféré, moniteur/position avec aperçu, mode d'affichage Borderless/Windowed).
- Position overlay visuelle (mini-écran avec cadre) au lieu de deux sliders + coin ; aperçu disponible sans changer d'onglet.
- Réglages : validation/retour sur hotkeys (conflits), rollback sur échec d'écriture, bouton « valeurs par défaut », marqueur « partagé avec le lobby » sur la rotation.
- Import custom : aperçu, drag & drop, conservation du format, détection de doublons, renommage, bouton « Afficher ».
