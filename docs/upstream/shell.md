# Upstream — processus principal (shell) : spécification de portage Rust/Tauri 2

Source : `LucaFontanot/dbd-map-overlay` v1.7.2 (Electron 40, JS CommonJS). Périmètre : tout sauf détection/OCR (`map-detector*`, `ocr/*`, `map-match.js`, renderer Vue). Les modules détecteur sont référencés uniquement par leur surface IPC.

Convention : « main » = processus principal Electron ; « renderer » = page Vue de la fenêtre principale ; « overlay »/« OBS » = pages `overlay.html`/`obs.html`.

---

## 1. Bootstrap (`index.js`)

Ordre exact :

1. `global.dirname = __dirname` (racine app, sert aux icônes `build/icon.png`, `src/images/icon.png`).
2. **Wayland** : si `isWayland()` et `--ozone-platform=x11` absent de `argv` → `spawn(process.execPath, [...argv.slice(1), '--ozone-platform=x11'], {stdio:'inherit'})`, le parent relaie `exit code` et sort ; sur `error` du spawn → log + `exit(1)`. Pas de lock, pas de fenêtre dans le parent.
   - `isWayland()` = `platform==='linux' && (XDG_SESSION_TYPE==='wayland' || WAYLAND_DISPLAY non vide)`. Les variables d'env survivent au respawn, donc `app-info.wayland` reste vrai.
3. Sinon : `installConsoleCapture()` en premier (les logs de démarrage de chaque module sont exportables).
4. Linux uniquement : `app.commandLine.appendSwitch('log-level','3')` (FATAL seul ; avant `whenReady`). Cause : handler GLib de Chromium qui spamme `g_object_ref assertion` via sharp. Sans objet en Rust (pas de sharp/Chromium GLib), mais à garder en tête pour les logs WebKitGTK.
5. `requestSingleInstanceLock()` ; si échec :
   - `process.argv.length <= 1` → après `whenReady`, `BrowserWindow({show:false})` + `dialog.showMessageBox` (type `info`, titre `App already running`, message `The application is already running.`, bouton `OK`) puis `app.quit()`.
   - sinon : log `Another instance is already running; forwarding args and exiting.` (si aucun arg `show-map=`), log `Sending args to application: …`, `app.quit()`. Les args sont transmis à l'instance primaire par le mécanisme natif Electron (`second-instance`).
   - `return` (aucun module instancié).
6. Instanciation (ordre) : `Settings` → `registerLogIpc(settings)` → `ObsWindow` → `OverlayWindow(settings)` → `MainWindow(obs, overlay, settings)` → `Hotkeys(mainWindow, settings)` → `UserData` → `TrayController(mainWindow)` → `StreamDeck` → `MapDetector(mainWindow, settings)` (puis `mainWindow.mapDetector = mapDetector`) → `API(settings)` → `PhotoSync(mainWindow, {onSynced: () => mapDetector.reloadRealms()})` → `Docs`.
   - Tous les `ipcMain.handle/on` sont donc enregistrés **avant** `app.ready` (le protocole `dbd-img` doit l'être avant `ready`).
7. Auto-start détection : si `settings.mapDetection` → `ocrLang = (ocrLanguage||'all').trim()` ; si `!== 'all'` → `mapDetector.startAutomatic()` (erreur loggée `MapDetector: failed to start automatic detection:`), sinon log et `settings.set('mapDetection', false)`.
8. `second-instance(event, argv)` : pour chaque `arg` de `argv.slice(1)` commençant par `show-map=` → `mapKey = arg.slice(arg.indexOf('=')+1)` ; log `Opening map: …` ; `mainWindow.send('external-map-command', mapKey)` (pas de validation côté main : la clé est résolue côté renderer via le catalogue). Log final `Received args from second instance: …`. **La fenêtre principale n'est pas ramenée au premier plan.**
9. `app.whenReady` → `createWindow()` = `mainWindow.show()`, `overlayWindow.show()`, `tray.create()` ; puis `api.ensureRegistered()` ; puis `app.on('activate')` : si `getAllWindows().length===0` → `createWindow()` (macOS uniquement en pratique).
10. `window-all-closed` : `app.quit()` sauf darwin. `before-quit` : `app.isQuiting = true` (laisse passer le `close` du main window en mode minimizeToTray, et `quitAndInstall`) puis `tray.destroy()`.

Fermeture de la fenêtre principale (`closed`) : `overlayWindow.close()` + `obsWindow.close()`.

---

## 2. Inventaire IPC

Renderer → main via `window.dbd` (preload `preload.js`). Liste blanche dans le preload ; **main revalide tout** (le preload n'est pas la frontière de sécurité). Hors liste → `throw Error('IPC channel not allowed: <ch>')` côté preload. `dbd.on` retourne une fonction de désabonnement et masque l'`IpcRendererEvent` (le listener reçoit seulement `...args`).

Les erreurs levées dans un `handle` arrivent au renderer préfixées `Error invoking remote method '<ch>': Error: <msg>` (le renderer retire ce préfixe par regex pour l'afficher, cf. Stream Deck). En Tauri : les commandes doivent renvoyer `Err(String)` avec le même message utile.

### 2.1 invoke (renderer → main, réponse promesse)

| Canal | Arguments / validation main | Réponse | Émetteur → Consommateur |
|---|---|---|---|
| `app-info` | aucun | `{version: string (package.json "version"), platform: process.platform, wayland: bool}` | `App.vue` → `main-window.js` |
| `get-displays` | aucun | `[{index, id, label, bounds:{x,y,width,height}}]` ; `label = display.label \|\| "Display {i+1} ({W}x{H}[ @ {Hz}Hz])"` avec `W/H = round(bounds * scaleFactor)` (physiques), `Hz = round(displayFrequency)` omis si 0 ; `index` = ordre `getAllDisplays()` | `OverlayTab.vue` → `main-window.js` |
| `get-settings` | aucun | objet réglages sans `token` (`forRenderer()`) | `services/settings.js` → `settings.js` |
| `set-setting` | `(key, value)` ; `key` ∈ clés de `RENDERER_WRITABLE` (`hasOwnProperty`) ET `validator(value)` vrai, sinon `throw 'set-setting: refused <key.slice(0,40)>'` | objet réglages complet sans `token` | `services/settings.js` → `settings.js` |
| `maps-sync` | aucun | `{ok:true, downloaded, failed, deleted}` ou `{ok:false, error}` ; appels concurrents partagent la même promesse | `App.vue` (1× au démarrage) → `photo-sync.js` |
| `get-dir-photos` | aucun | `string[]` chemins relatifs à `<userData>/photo` **avec séparateur natif** et préfixe séparateur (`file.replace(fileDir,"")` → ex. `\Creator\Realm\Map.png` sous Windows, `/Creator/Realm/Map.png` sous Linux), hors `.md5cache.json*` et `*.part`. Crée le dossier si absent. Récursif | `catalog.js` → `user-data.js` |
| `get-custom-photos` | aucun | idem sur `<userData>/custom` | `catalog.js` → `user-data.js` |
| `read-photo-data` | `fileName` (string) → `safeJoin(userData/photo, fileName)` (throw si échappe) | `Buffer`/`Uint8Array` ; **vide si ENOENT** ; autres erreurs loggées + vide | `catalog.js` (miniatures) |
| `read-custom-data` | idem sur `custom` | idem | `catalog.js`, `player.js` |
| `write-custom-data` | `(fileName, data)` : `fileName` string, regex `^[^/\\\0]{1,120}\.png$`, sans `..` ; `data instanceof Uint8Array`, `0 < len ≤ 20 971 520` ; `image-size(buffer)` doit parser ; sinon `throw 'write-custom-data: invalid name' \| 'invalid image data' \| 'not an image'`. Crée le dossier parent, écrit sans tmp/rename | `undefined` | `CustomMapsView.vue` |
| `delete-custom-data` | `fileName` → `safeJoin(custom, …)` ; `rm force` (idempotent) | `undefined` | `CustomMapsView.vue` |
| `docs-get` | `name` ∈ `{privacy,faq,changelog,credits}` sinon `throw 'docs-get: unknown document'` | `string` markdown | `DocView.vue` → `docs.js` |
| `lobby-create` | aucun | JSON serveur ou `null` | `lobby.js` → `api.js` (PoW) |
| `lobby-join` | `code` : `Number.isInteger` sinon throw `lobby-join: invalid code` | JSON serveur ou `null` | PoW |
| `lobby-set-status` | `(id, status)` : `isId(id)` && `typeof status==='boolean'` | JSON / `null` | — |
| `lobby-leave` | `id` : `isId` | JSON / `null` | — |
| `lobby-set-map` | `(id, map, type, rotation)` : `isId(id)`, `map` string ≤ 20 971 520 car., `type ∈ {standard,custom}` ; `rotation` fini sinon 0 | JSON / `null` | — |
| `lobby-get` | `id` : `isId` | JSON / `null` | — |
| `lobby-custom-image` | `id` : `isId` | JSON / `null` | — |
| `map-detector-status` | — | `bool` (`!!(_stateMachine \|\| _keybindDetector)`) | `detection.js` → map-detector (autre agent) |
| `map-detector-start-automatic` / `-stop-automatic` | — | — | `detection.js` |
| `get-system-hotkeys` | — | `{ [actionId]: accelerator }` (4 entrées, défaut si vide) | `hotkeys.js` (service renderer) → `hotkeys.js` |
| `dialog:selectDirectory` | — ; `dialog.showOpenDialog({properties:['openDirectory'], title:'Select Stream Controller Directory'})` ; mémorise chaque dossier choisi (`path.resolve`) dans `allowedDirs` | `{canceled, filePaths}` | `StreamDeckTab.vue` → `stream-deck.js` |
| `streamdeck:create` | objet options, cf. §9 | `{pages:n, dir}` ou throw | `StreamDeckTab.vue` |
| `logs:save` | `rendererLog` string (sinon throw `logs:save: invalid log`), tronqué à ses **2 Mo derniers** si > 2 097 152 | chemin du fichier | `logger.js` → `logs.js` |

`isId(v)` = nombre fini, ou string de 1 à 100 caractères.

Les canaux `map-detector-reload-realms` (handle) existe côté main mais n'est **pas** dans la liste blanche du preload (usage interne `PhotoSync.onSynced`, appel direct de méthode).

### 2.2 send (renderer → main, fire-and-forget)

| Canal | Arguments / validation | Effet | Émetteur → Consommateur |
|---|---|---|---|
| `map-change` | `(map, opts)`. `opts` non-objet → `{}`. `opts.preview` (bool), `opts.fromDetector` (bool). `map` : string (chemin `/…` ou `\…`, ou base64 PNG/JPEG), `""` ou non-string → masque | cf. §5.4 ; exceptions loggées `map-change failed:` | `player.js` → `main-window.js` |
| `obs-open` | ignoré (args) | `obsWindow.show()` | `App.vue` |
| `set-mouse-drag` | `drag` ; seul `drag === true` active la souris | `window.setIgnoreMouseEvents(false)` si `true`, sinon `setIgnoreMouseEvents(true)` (sans `forward`) ; no-op si fenêtre absente/détruite | `player.js` (`setPositioning`) → `overlay-window.js` |
| `save-hotkeys` | `{hotkey: string 1..60, mapkey: string 1..400, id?: string 1..100}` sinon `warn "Hotkey or map not selected"` et return | cf. §6.3 | `hotkeys.js` (renderer) |
| `load-hotkeys` | ignoré | `loadKeys()` (re-register + push état au renderer) | `hotkeys.js` init |
| `delete-hotkey` | `id` string 1..100 sinon return | cf. §6.3 | — |
| `save-system-hotkey` | `{actionId: string 1..40, accelerator: string 1..60}` | cf. §6.4 | — |
| `reset-system-hotkey` | `{actionId}` | cf. §6.4 | — |

### 2.3 on (main → renderer fenêtre principale ; `MainWindow.send`)

`send` est no-op si la fenêtre est absente/détruite.

| Canal | Payload | Émetteur main | Consommateur renderer |
|---|---|---|---|
| `settings-updated` | objet réglages sans token | `settings.on('change')` (à **chaque** `set`, y compris écritures main : overlayX/Y, token (filtré), hotkeys, mapDetection) | `settings.js` (met à jour le cache) |
| `update-message` | string (message toast/snackbar) | updater, `sendUpdate()` utilisé aussi par hotkeys | `App.vue` `notify()` |
| `maps-sync-progress` | `string` ou `null` (fin) | `photo-sync.js` | `App.vue` (écran de chargement) |
| `check-lobby-update` | — | hotkey système `check-lobby` | `lobby.js` `checkUpdate()` |
| `toggle-map` | — | hotkey `toggle-map` | `player.toggle()` |
| `rotate-map` | — | hotkey `rotate-map` | `player.rotate()` |
| `show-map-command` | string clé `Realm/Map` (détecteur) | map-detector | `player.js` |
| `external-map-command` | string `Creator/Realm/Map` | `second-instance` (`show-map=`) | `player.js` |
| `map-detector-clear` | string raison | map-detector | `player.js` |
| `map-detector-model-status` | `{state:'downloading'\|'ready'\|'error', code?, modelId?, message}` | map-detector | `detection.js` |
| `map-detector-keybind-status` | `'scanning'\|'matched'\|'not-found'` (+ objet pour « Auto-detect is off ») | map-detector | `detection.js` |
| `hotkey-pressed` | string `mapKey` | hotkey custom | `player.js` |
| `hotkey-updated` | `{ [accelerator]: {id, mapKey} }` (contenu brut de `hotkeys.json`, ou `{}`) | `loadKeys()` | `hotkeys.js` |
| `system-hotkeys-updated` | `{ [actionId]: accelerator }` | `loadKeys()` (toujours **en dernier**) | `hotkeys.js` |

Les canaux `map-detector-*` sont spécifiés par l'agent détection ; seul leur transport est listé ici.

### 2.4 Canaux main → overlay / OBS (preload `overlay-preload.js`, `window.overlay`)

API exposée : `onMapChange(listener)` (écoute `map-change`, `listener(...args)`), `onMapHide(listener)` (écoute `map-hide`). Aucun canal montant.

| Canal | Cible | Arguments |
|---|---|---|
| `map-change` (overlay) | `OverlayWindow.send` | `(bytes: Uint8Array, size: number\|string (settings.size brut), opacity: number\|string, draggable: bool, rotation: number, layout: {box:{width,height}, align:{x,y}})` ; `bytes` de longueur 0 ⇒ masquer (setting `hideOverlay`) |
| `map-change` (OBS) | `ObsWindow.send` | `(bytes, size)` uniquement |
| `map-hide` | les deux | aucun argument |

Comportement de la page (`overlay.js`, partagé overlay/OBS) à reproduire côté front :
- Révoque l'ancien object URL ; si `bytes` vide/absent → `img.hidden = true` ; sinon `Blob` → `img.src`, `hidden=false`.
- `img.style.width = size+'px'` ; `opacity` appliquée si `!== undefined` (OBS : jamais d'opacité, image pleine) ; `transform: rotate(${rotation||0}deg)`.
- Si `frame` (overlay seulement) et `layout` : `#frame` `width/height = layout.box` ; `body.justifyContent = FLEX[align.x]`, `body.alignItems = FLEX[align.y]` avec `FLEX = {start:'flex-start', center:'center', end:'flex-end'}` (défaut `center`).
- `body.style.webkitAppRegion = draggable ? 'drag' : 'no-drag'` (en Tauri : `data-tauri-drag-region` / `startDragging()`).
- `map-hide` → `img.hidden = true`.

CSP des 3 pages : `default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data: dbd-img:; font-src 'self' data:; connect-src 'self'`. La page principale ajoute à `img-src` : `https://raw.githubusercontent.com https://github.com https://*.githubusercontent.com`. Aucune connexion réseau depuis le renderer.

---

## 3. Réglages (`<userData>/settings-app.json`)

JSON plat (`JSON.stringify(settings)`, compact, UTF-8), classe `Settings extends EventEmitter` (événement `change(key, value, settings)` émis à chaque `set`).

### 3.1 Clés

Défauts (`defaultConfig`). `RW` = écrivable par le renderer via `set-setting` (`RENDERER_WRITABLE`) ; sinon main seul.

| Clé | Type | Défaut | RW | Validation renderer | Lecteurs / effet |
|---|---|---|---|---|---|
| `size` | number (accepte aussi string numérique) | `250` | oui | `isNumberish` ∧ `50 ≤ Number(v) ≤ 500` | `applyMapChange` (`parseInt`) : largeur affichée de la carte ; envoyé aux pages overlay/OBS (valeur brute) |
| `position` | number (ou string) | `1` | oui | numberish ∧ ∈ {1,2,3,4} | preset de coin (1 HG, 2 HD, 3 BG, 4 BD) → glide par défaut ; alignement |
| `opacity` | number | `0.5` | oui | numberish ∧ `0.1 ≤ v ≤ 1` | overlay uniquement |
| `id` | string UUID \| number | généré `randomUUID()` si falsy | **non** | — | écrit par `api.register` (id serveur) ; jamais exporté dans le log |
| `draggable` | bool | `false` | oui | `typeof boolean` | mode positionnement absolu `overlayX/Y` + sauvegarde au drag ; alignement `center` |
| `hideOverlay` | bool | `false` | oui | bool | envoie `Uint8Array(0)` à l'overlay (OBS non concernée) |
| `token` | string | `""` | **non**, **privé** (jamais envoyé au renderer) | — | `api.js` : champ `user` des requêtes |
| `minimizeToTray` | bool | `false` | oui | bool | handlers `minimize` et `close` de la fenêtre principale |
| `disableFaqPopup` | bool | `false` | oui | bool | renderer seul (popup FAQ) |
| `rotation` | number (degrés) | `0` | oui | `isFiniteNumber` ∧ `0 ≤ v < 360` (**number strict**, pas string) | `rotatedSize`, `rotate(deg)` dans l'overlay |
| `monitor` | integer | `0` | oui | `Number.isInteger` ∧ `≥ 0` | index dans `getAllDisplays()` (`parseInt(...)\|\|0`, repli `displays[0]`, repli primaire) |
| `overlayX` | number \| null | `null` | **non** | — | position drag (`settings.get('overlayX') \|\| 0`) ; écrit par `OverlayWindow.savePosition` |
| `overlayY` | number \| null | `null` | **non** | — | idem |
| `glideX` | number 0..100 \| null | `null` | oui | `null` ou nombre fini ∈ [0,100] | placement absolu horizontal en % de l'espace libre ; `null` ⇒ preset de `position` |
| `glideY` | number 0..100 \| null | `null` | oui | idem | idem vertical |
| `mapDetection` | bool | `false` | oui | bool | switch maître auto-détection ; remis à `false` par main si `ocrLanguage==='all'` au démarrage |
| `ocrLanguage` | string | `'all'` | oui | `typeof string` ∧ `length ≤ 200` | code type tesseract (`eng`, `deu`, `chi_tra`…) → modèle OCR ; lu par détecteur |
| `preferredCreator` | string | `''` | oui | string ≤ 200 | créateur préféré (matching) ; renderer + détecteur |
| `detectInCustoms` | bool | `true` | oui | bool | détecteur |
| `endgameDetection` | bool | `false` | oui | bool | détecteur |
| `detectionMode` | `'automatic'\|'keybind'` | `'automatic'` | oui | égalité stricte à l'une des deux | détecteur + `Hotkeys` : à chaque changement, `loadKeys()` (enregistre/retire `detect-map`) |
| `hotkeyCheckLobby` | string accelerator Electron | `'CommandOrControl+P'` | **non** (via `save-system-hotkey`) | cf. §6.4 | hotkey `check-lobby` |
| `hotkeyToggleMap` | string | `'CommandOrControl+H'` | non | idem | `toggle-map` |
| `hotkeyRotateMap` | string | `'CommandOrControl+R'` | non | idem | `rotate-map` |
| `hotkeyDetectMap` | string | `'F8'` | non | idem | `detect-map` |

Notes de portage :
- Les clés inconnues déjà présentes dans le fichier sont **conservées** (le fichier parsé est utilisé tel quel puis complété par les défauts manquants) : utiliser un `serde_json::Map` / flatten `extra`, ne pas perdre les clés d'anciennes versions.
- Les types sont hétérogènes à l'entrée (`size`, `position`, `opacity` peuvent être string numérique) : les lecteurs font `parseInt`/`parseFloat` ; conserver cette tolérance (type `Value` ou désérialiseur permissif).
- Le renderer lit avec `??` : `false` sauvegardé reste `false` (comparer `=== true` / `!== false`). `settings.init()` = unique promesse d'init.
- `forRenderer()` = copie sans `PRIVATE_KEYS = ['token']`. `get-settings`, `set-setting` et `settings-updated` passent par elle.

### 3.2 Mécanique d'écriture

- Chemin : `app.getPath('userData')/settings-app.json` (Electron : `%APPDATA%/dbd-map` ou `~/.config/dbd-map`, nom = `package.json` `name` = `dbd-map`, cf. §11).
- Chargement (`load`) : lecture sync UTF-8. `ENOENT` → défauts (silencieux) ; autre erreur lecture → log `Settings: cannot read settings file:` + défauts. JSON invalide ou **non-objet / tableau** → log, copie `settings-app.json` → `settings-app.json.bak` (`copyFileSync`, écrase le `.bak` précédent ; échec loggé), défauts.
- Au constructeur : complète chaque clé de `defaultConfig` valant `undefined` ; génère `id = randomUUID()` si falsy ; si changé → `persist()` immédiat.
- `set(key, value)` : affecte en mémoire, `clearTimeout` puis `setTimeout(flush, 250 ms)` (debounce trailing — sliders ~60 ms), puis émet `change` **immédiatement** (donc `settings-updated` part avant l'écriture disque). Aucune comparaison ancien/nouvelle valeur : un `set` identique ré-émet quand même.
- `flush()` : no-op si pas de timer en attente ; sinon annule et `persist()`. Appelé sur `app.on('will-quit')`.
- `persist()` : écrit `settings-app.json.tmp` (`writeFileSync`, JSON compact) puis `renameSync` vers la cible (remplacement atomique). Échec → log `Settings: failed to save settings:`, pas de retry.
- Pas de migration de version, pas de `schema_version`.

Effets en cascade d'un `set` (écouteurs de `change`) : `MainWindow` → `settings-updated` ; `Hotkeys` → si `key==='detectionMode'` → `loadKeys()` ; (détecteur : voir autre agent).
Un changement de `size/opacity/rotation/position/glide*/monitor/draggable/hideOverlay` **ne repositionne pas** l'overlay par lui-même : le renderer renvoie `map-change` (aperçu ou carte courante) pour réappliquer (`player.js` : `sendMap`/`sendPreview`).

---

## 4. Fenêtres

`securePreferences(preload)` (commun) : `{preload: <src/core>/<preload>, contextIsolation:true, nodeIntegration:false, sandbox:true, webSecurity:true, spellcheck:false}`. En Tauri : pas de sandbox équivalent ; remplacer par capabilities Tauri 2 restreintes + commandes allow-listées (la liste §2 est la surface).

`loadPage(win, 'index'|'overlay'|'obs')` = `loadFile(out/renderer/<page>.html)`.

`lockDownWebContents(webContents, shell)` sur **chaque** fenêtre : `setWindowOpenHandler` → ouvre l'URL dans le navigateur système si `http:`/`https:` (sinon `warn 'Blocked opening non-http(s) URL:'`), retourne toujours `deny` ; `will-navigate` → si `url === webContents.getURL()` laisse passer, sinon `preventDefault` + même logique openExternal.

### 4.1 Fenêtre principale (`main-window.js`)

| Option | Valeur |
|---|---|
| width × height | `1180 × 760` |
| minWidth × minHeight | `760 × 520` |
| backgroundColor | `#0d0e12` |
| title | `DBD Map Overlay` |
| icon | `<root>/build/icon.png` |
| frame / transparent / alwaysOnTop | défauts (cadre natif, opaque, normal) |
| menu | `setMenu(null)` sauf `DEBUG==='true'` (alors `openDevTools()`) |

- `show()` idempotent : si fenêtre existante non détruite → `window.show()` et retour ; sinon recrée.
- `minimize` : si `minimizeToTray` → `preventDefault()` + `hide()`.
- `close` : si `minimizeToTray` et `!app.isQuiting` → `preventDefault()` + `hide()` (le handler retourne `false`, sans effet).
- `closed` : ferme overlay et OBS.
- Après création : `checkUpdates()`.
- API interne : `send(event,...data)`, `sendUpdate(msg)` (= `send('update-message', msg)`), `focus()`, `isVisible()` (false si détruite), `hide()`.

### 4.2 Overlay (`overlay-window.js`)

Constructeur `BrowserWindow` :

| Option | Valeur |
|---|---|
| width, height | `0, 0` |
| x, y | `savedX/savedY` si `draggable` **et** valeur ∉ {null, undefined}, sinon `0` |
| maximizable | `true` |
| minimizable | `false` |
| focusable | `false` |
| skipTaskbar | `true` |
| alwaysOnTop | `true` |
| frame | `false` |
| transparent | `true` |
| webPreferences | `securePreferences('overlay-preload.js')` |

Après création :
1. `loadPage('overlay')`, `lockDownWebContents`.
2. `setAlwaysOnTop(true, level)` avec `level = 'pop-up-menu'` sur win32 (`screen-saver` y est ignoré silencieusement ; `pop-up-menu` → `HWND_TOPMOST`, reste au-dessus des jeux plein écran), `'screen-saver'` ailleurs.
3. `setVisibleOnAllWorkspaces(true, {visibleOnFullScreen:true})`, `setSkipTaskbar(true)`.
4. `setIgnoreMouseEvents(true, {forward:true})` (click-through, état initial).
5. win32 : `setInterval(1000 ms)` ré-applique `setAlwaysOnTop(true,'pop-up-menu')` (si fenêtre vivante) ; effacé dans `close()`.
6. Sauvegarde de position (cf. 4.2.1).

`show()` idempotent (retour si déjà vivante). `close()` : annule timers (`_moveSaveTimer`, `_alwaysOnTopInterval`), `window.close()`, `window=null`. Méthodes déléguées : `setBounds`, `setSize`, `setPosition`, `getBounds` (`{width:0,height:0}` si absente), `send`.

**Click-through** : `set-mouse-drag(true)` → `setIgnoreMouseEvents(false)` (la page peut capter la souris/`-webkit-app-region:drag`) ; tout autre argument → `setIgnoreMouseEvents(true)` **sans** `forward`. Le renderer l'émet via `player.setPositioning(on)` (entrée/sortie du mode « positionner »; `sendMap` quitte le mode si actif).

#### 4.2.1 Sauvegarde de position (drag)

- `moved` → `savePosition()` immédiat ; `move` → debounce `300 ms` (`MOVE_SAVE_DEBOUNCE_MS`) puis `savePosition()` (`moved` n'existe pas sous Linux).
- `savePosition()` : annule le timer ; return si `!draggable`, fenêtre absente, ou `bounds.x/y` identiques à `overlayX/overlayY` ; sinon `settings.set('overlayX', x)` et `('overlayY', y)` (deux `set` ⇒ deux `settings-updated`).

### 4.3 OBS (`obs-window.js`)

| Option | Valeur |
|---|---|
| width × height | `700 × 700` |
| title | `DBD Map Overlay for OBS` |
| icon | `<root>/build/icon.png` |
| frame, transparent, alwaysOnTop… | défauts (fenêtre normale **opaque**, capturable par OBS « Window Capture ») |
| menu | `setMenu(null)` |

- `show()` idempotent (ne refait rien si déjà ouverte — pas de focus).
- **Replay** : `send(event,...data)` mémorise `lastMapMessage = [event,...data]` pour `map-change` et `map-hide` **même si la fenêtre n'existe pas encore** ; sur `webContents 'did-finish-load'` → `send(...lastMapMessage)` (rejoue le dernier message). `close()` ne vide pas `lastMapMessage` (il survit à la fermeture/réouverture).
- Fermée avec la fenêtre principale. Ouverte uniquement par `obs-open`.
- Reçoit `(bytes, size)` seulement (pas d'opacité/rotation/layout) et **jamais** les aperçus (`opts.preview`).

### 4.4 Protocole `dbd-img://`

- Enregistré par `UserData.registerImageProtocol()` (appelé dans le constructeur, **avant ready**) : `registerSchemesAsPrivileged([{scheme:'dbd-img', privileges:{standard:true, secure:true, supportFetchAPI:true}}])`. Handler installé à `whenReady`.
- URL : `dbd-img://<kind>/<url-encoded relative path>` avec `kind ∈ {photo, custom}` (= `url.hostname`) ; custom porte `?v=<customVersion>` (cache-bust, ignoré côté main).
- Handler : `hostname ∉ {photo,custom}` → `404` ; `rel = decodeURIComponent(url.pathname)` ; `file = safeJoin(<userData>/<kind>, rel)` ; si basename commence par `.md5cache.json` → `404` ; sinon `net.fetch(pathToFileURL(file))` (sert le fichier, MIME déduit). Toute exception (échappement, ENOENT…) → `404` corps vide.
- En Tauri : `register_uri_scheme_protocol("dbd-img", …)` ; mêmes règles de confinement.

### 4.5 Mises à jour automatiques (`main-window.js`)

- `electron-updater` (`autoUpdater`), source **GitHub Releases** : aucun bloc `publish` dans `package.json` — electron-builder déduit le provider GitHub du remote git (`LucaFontanot/dbd-map-overlay`) à la publication (`electron-builder -wl --publish always`, token GitHub requis). Cibles : win `nsis` + `portable`, linux `deb`, `rpm`, `AppImage`.
- `registerUpdater()` une fois par process (dans le constructeur). `DBD_DEV_UPDATER==='true'` → `forceDevUpdateConfig = true` (lit `dev-app-update.yml`, absent du dépôt).
- Messages envoyés via `update-message` (chaînes exactes) : `Checking for update...`, `Update available.`, `App is up to date.`, `Error while updating: <err>`, `Download speed: <int KB/s>KB/s - Downloaded <int %>%` (`parseInt(bytesPerSecond/1024)`, `parseInt(percent)`), `Update downloaded. The will update on next restart.` (faute d'origine).
- `checkUpdates()` (appelé à chaque `show()` mais protégé par `updateCheckScheduled`) : après **2000 ms**, envoie `Checking for updates...` puis `checkForUpdatesAndNotify()` ; échec → log + `Error while updating: <err>`. Pas de bouton « installer maintenant » : installation au prochain redémarrage (`autoDownload` par défaut, `autoInstallOnAppQuit` par défaut). `before-quit` positionne `isQuiting` pour ne pas bloquer `quitAndInstall`.
- Équivalent Tauri : `tauri-plugin-updater` + endpoint `latest.json` GitHub Releases, signature minisign (nouvelle clé), à concevoir.

---

## 5. Placement et dimensionnement de l'overlay

### 5.1 Fonctions pures (`overlay-position.js`, partagé renderer/main — à porter en Rust ET à garder testable)

```
PRESET_GLIDE = {"1":{x:0,y:0}, "2":{x:100,y:0}, "3":{x:0,y:100}, "4":{x:100,y:100}}
presetToGlide(position) = PRESET_GLIDE[String(position)] ?? PRESET_GLIDE["1"]
clampPercent(v, fallback): n = parseFloat(v); non fini → fallback; sinon clamp(n, 0, 100)

computeOverlayPosition({workArea, overlayWidth, overlayHeight, position, glideX, glideY}):
  freeW = max(0, workArea.width  - overlayWidth)
  freeH = max(0, workArea.height - overlayHeight)
  preset = presetToGlide(position)
  gx = clampPercent(glideX, preset.x); gy = clampPercent(glideY, preset.y)
  return { x: workArea.x + round(gx/100*freeW), y: workArea.y + round(gy/100*freeH) }

overlayArea(display, {platform, displayCount}):
  platform=='linux' && displayCount>1 && display.bounds → display.bounds
  sinon display.workArea ?? display.bounds
  (raison: X11/XWayland — _NET_WORKAREA global ⇒ barre d'un petit moniteur rogne le grand; issue #32)

overlayAlign({position, glideX, glideY, draggable}):
  draggable → {x:'center', y:'center'}
  preset = presetToGlide(position)
  edge(g) = g<=0 ? 'start' : g>=100 ? 'end' : 'center'
  → {x: edge(clampPercent(glideX, preset.x)), y: edge(clampPercent(glideY, preset.y))}

rotatedSize({width, height, rotation}):
  a = (parseFloat(rotation)||0)*π/180 ; c=|cos a| ; s=|sin a|
  → { width: round(width*c + height*s), height: round(width*s + height*c) }
```
`Math.round` JS = arrondi vers +∞ sur les .5 (`-0.5→0`) ; en Rust utiliser `(x + 0.5).floor()` pour valeurs positives (toutes ici positives).

### 5.2 `resolveMapImage(map)` (bytes)

- `map` ne commence ni par `\` ni par `/` → `base64decode(map)`.
- Sinon : `rel = map.replace(\\ → /)` ; candidats `[safeJoin(<userData>/photo, rel), safeJoin(<userData>/custom, rel)]` ; si `safeJoin` jette → `warn 'map-change: rejected path'` + retourne `null` (→ masquer). Lit le premier qui existe. Les erreurs `ENOENT, EISDIR, ENOTDIR, ENAMETOOLONG` sont silencieuses (un base64 JPEG commence par `/9j/`, donc un miss est normal) ; autres erreurs loggées `map-change: cannot read`.
- Aucun fichier → repli **base64 decode** de la chaîne entière (comportement legacy). En Rust : tenter `base64` seulement si la lecture échoue.

### 5.3 `safeJoin(base, rel)`

`rel` non-string → throw ; contient `\0` → throw ; `rel.replace(\\→/).replace(^/+→'')` ; `resolved = resolve(resolve(base), cleaned)` ; `relative(root, resolved)` commençant par `..` ou absolu → throw `safeJoin: "<rel>" escapes <root>`. Les clés `/Creator/Realm/Map.png` (slash de tête) sont donc relatives à `base`. À utiliser pour **tout** chemin IPC/protocole sous userData. (Attention : `startsWith('..')` rejette aussi un fichier nommé `..foo` — comportement conservé à l'identique ou durci avec comparaison par composants.)

### 5.4 `applyMapChange(map, opts, request)` — algorithme exact

Compteurs monotones : `overlayRequest`, `obsRequest` (init 0). À la réception de `map-change` : `request = {overlay: ++overlayRequest, obs: opts.preview ? null : ++obsRequest}` (l'aperçu n'incrémente **pas** le compteur OBS). Erreurs attrapées + `console.error('map-change failed:')`.

1. Si `!opts.fromDetector && !opts.preview && mapDetector` → `mapDetector.stop()` (toute sélection utilisateur arrête la détection ; l'aperçu et les picks détecteur non).
2. `map` falsy ou non-string → `overlay.send('map-hide')` ; `if(!opts.preview) obs.send('map-hide')` ; fin.
3. `imgData = await resolveMapImage(map)` (asynchrone ⇒ course possible).
4. `overlayCurrent = request.overlay === overlayRequest` ; `obsCurrent = !opts.preview && request.obs === obsRequest`. Aucun des deux → return (requête obsolète).
5. `imgData === null` → `map-hide` à l'overlay si `overlayCurrent`, à OBS si `obsCurrent` ; fin.
6. `bytes = new Uint8Array(imgData)`. Si `obsCurrent` → `obs.send('map-change', bytes, settings.size)`. Si `!overlayCurrent` → fin. (Aperçu : jamais vers OBS.)
7. `dimensions = imageSize(imgData)` (width/height natifs ; peut throw → catché plus haut, rien n'est envoyé à l'overlay).
8. `displays = getAllDisplays()` ; `monitorIndex = parseInt(settings.monitor) || 0` ; `selectedDisplay = displays[monitorIndex] ?? displays[0] ?? primaryDisplay`.
9. `displayWidth = parseInt(settings.size)` ; `rotated = rotatedSize({width: displayWidth, height: displayWidth/dim.width*dim.height, rotation: settings.rotation})`. **Aucun padding** (anciens `width+5`, `height*1.1` supprimés : laissaient un vide rendant le coin inatteignable).
10. `draggable = settings.draggable` ; `{x,y}` = si draggable `{overlayX||0, overlayY||0}` sinon `computeOverlayPosition({workArea: overlayArea(selectedDisplay,{platform: process.platform, displayCount: displays.length}), overlayWidth: rotated.width, overlayHeight: rotated.height, position, glideX, glideY})`.
11. **Un seul** `overlay.setBounds({x,y,width: rotated.width, height: rotated.height})` (jamais `setSize`+`setPosition` : en mise à l'échelle fractionnaire, p.ex. Cinnamon 1.2, Electron arrondit vers l'extérieur et la fenêtre grossit de 1 DIP à chaque appel).
12. `layout = {box: rotated, align: overlayAlign({position, glideX, glideY, draggable})}` — la fenêtre finit 1-2 DIP plus grande que demandé ; `#frame` colle le bord « snappé ».
13. `overlayBytes = settings.hideOverlay ? Uint8Array(0) : bytes` ; `overlay.send('map-change', overlayBytes, settings.size, settings.opacity, settings.draggable, settings.rotation, layout)`.

Notes : l'overlay conserve `ignoreMouseEvents` tel quel ; aucun `show()`/`hide()` de fenêtre sur masquage (la fenêtre reste affichée, vide). Coordonnées en DIP (logiques) ; en Tauri/winit penser `LogicalPosition/LogicalSize` et `scale_factor` par moniteur, `monitor` index ↔ `available_monitors()` (ordre non garanti identique, à stabiliser).

### 5.5 Choix du moniteur (`get-displays`)
Renvoie `index`/`id`/`label`/`bounds` (logiques) ; l'index stocké dans `monitor` est l'index de `getAllDisplays()`. Aucune gestion d'événement de branchement/débranchement d'écran (repli sur `displays[0]` si l'index disparaît).

### 5.6 Glisser-déposer
- Réglage `draggable=true` → l'overlay est positionné à `(overlayX||0, overlayY||0)` ; le renderer envoie `set-mouse-drag(true)` pendant le positionnement ; la page met `-webkit-app-region: drag` (drag natif OS). Wayland : déplacement de fenêtre non supporté → d'où `glideX/Y` (curseurs en % comme alternative sans souris) et respawn forcé en X11.
- Sauvegarde : cf. §4.2.1.

---

## 6. Raccourcis globaux (`hotkeys.js`, `hotkeys-constants.js`)

### 6.1 Modèle de données

**Système** (4 actions, `SYSTEM_HOTKEY_DEFS`) — valeur stockée dans les réglages (§3), format accelerator Electron :

| actionId | clé réglage | défaut | description (utilisée dans les messages de conflit) | effet |
|---|---|---|---|---|
| `check-lobby` | `hotkeyCheckLobby` | `CommandOrControl+P` | `Reload Map when in a Lobby` | `win.send('check-lobby-update')` |
| `toggle-map` | `hotkeyToggleMap` | `CommandOrControl+H` | `Hide currently open Map` | `win.send('toggle-map')` |
| `rotate-map` | `hotkeyRotateMap` | `CommandOrControl+R` | `Rotate Map by 90 degrees` | `win.send('rotate-map')` |
| `detect-map` | `hotkeyDetectMap` | `F8` | `Detect map now (keybind detection mode)` | **main** : `mapDetector.triggerKeybindDetection()` (pas d'IPC) |

`detect-map` : F8 car DBD n'utilise aucune touche F ; Ctrl/Shift+touche se déclencherait en s'accroupissant/sprintant. Un raccourci global **avale** la touche pour le jeu.

**Personnalisés** : `<userData>/hotkeys.json`, objet `{ "<accelerator tel que saisi>": { "id": "<uuid>", "mapKey": "<Creator/Realm/Map…>" } }`, écrit `JSON.stringify(saved, null, 2)` UTF-8 (écriture directe, **pas** tmp+rename). La clé est l'accelerator « comme tapé » (ex. `Ctrl+H`), pas forcément la forme Electron. Le renderer envoie `display.replace(/\s*\+\s*/g,'+')` (sans espaces).

**Fonctions de normalisation** (partagées) :
- `acceleratorToDisplay(a)` : `a ? a.replace('CommandOrControl','Ctrl').replace('Command','Cmd').replace('Control','Ctrl').replace(/\+/g,' + ') : ''` (un seul remplacement par motif — `replace` string = première occurrence).
- `displayToAccelerator(d)` : `d ? d.replace(/\s*\+\s*/g,'+').replace('Ctrl','CommandOrControl').replace('Cmd','CommandOrControl').replace('CommandOrControl+CommandOrControl','CommandOrControl').trim() : ''`.
- `normalizeAccelerator(a)` : `a.replace(/\s*\+\s*/g,'+').trim()`.
- `canonicalAccelerator(a) = displayToAccelerator(a||'')` : sert à toutes les comparaisons de conflit (compare `Ctrl+H` ≡ `CommandOrControl+H`). Comparaison **sensible à la casse** (pas de lowercasing) — un `ctrl+h` ne conflicte pas avec `Ctrl+H`.

### 6.2 Enregistrement (`loadKeys()`)

1. `globalShortcut.unregisterAll()`.
2. `registerSystemHotkeys()` sur `activeSystemHotkeys()` = `getSystemHotkeys()` (valeur réglage `||` défaut) **moins** `detect-map` si `detectionMode !== 'keybind'`. Pour chaque action : `safeRegister(accel, cb)` ; si ça renvoie faux ou lance (`Invalid accelerator`, warn) → `warn` + `sendUpdate('Failed to register "<display>"')`. Log `"<accel> pressed → <ipcEvent|actionId>"` à chaque déclenchement.
3. Si `hotkeys.json` absent → log, `send('hotkey-updated', {})` ; sinon parse → `send('hotkey-updated', parsed)` puis `registerCustomHotkeys(parsed)` ; parse KO → log erreur + `send('hotkey-updated', {})`.
4. `registerCustomHotkeys` : ensemble `systemAccelerators` = canoniques des hotkeys système **actives** ; pour chaque entrée `{mapKey,id}` : si canonique ∈ système → `warn "Skipping custom hotkey … conflicts"` et saute (les systèmes gagnent) ; sinon `safeRegister(hotkey, () => win.send('hotkey-pressed', mapKey))` ; échec → `sendUpdate('Failed to register "<hotkey>"')` (hotkey brute, pas display).
5. `send('system-hotkeys-updated', getSystemHotkeys())` (**inclut** `detect-map` même inactif).

`loadKeys` est déclenché par : `load-hotkeys` (renderer au démarrage), `save-hotkeys` OK, `delete-hotkey` OK, `save-system-hotkey` OK, `reset-system-hotkey`, `detectionMode` changé. Les hotkeys **ne sont enregistrées qu'au premier `load-hotkeys`** du renderer (pas au démarrage main).

### 6.3 Hotkeys personnalisées

`save-hotkeys {hotkey, mapkey, id?}` :
1. Validation de forme (§2.2).
2. Lit `hotkeys.json` (échec parse → log, repart de `{}`).
3. Conflit avec un système (toutes les 4 actions, **y compris** `detect-map` même hors mode keybind) : `sendUpdate('Conflict: "<display>" is already used by a system hotkey.')` et return.
4. `id = incomingId || saved[hotkey]?.id || randomUUID()` ; `saved[hotkey] = {id, mapKey: mapkey}` (même accelerator ⇒ écrase) ; écrit le fichier ; `sendUpdate('Hotkey saved successfully.')` ; `loadKeys()`. Échec écriture → `sendUpdate('Failed to save hotkey.')`.
   Pas de contrôle d'unicité entre personnalisées autre que la clé exacte du dict (`Ctrl+H` et `CommandOrControl+H` peuvent coexister dans le fichier ; la 2ᵉ registration échoue ou doublonne).

`delete-hotkey id` : trouve la clé dont `saved[k].id === id` ; supprime, réécrit, `sendUpdate('Hotkey deleted.')`, `loadKeys()` ; sinon warn `No hotkey found for id`.

### 6.4 Hotkeys système

- `save-system-hotkey {actionId, accelerator}` : formes ; `actionId` doit être une clé de `ACTION_TO_SETTING_KEY` (`hasOwnProperty`), sinon `sendUpdate('Failed to save hotkey: unknown action.')` ; données manquantes → `'Failed to save hotkey: missing data.'`. Conflit avec **une autre** action système (comparaison canonique) → `sendUpdate('Conflict: "<display>" is already bound to "<description de l'autre>".')` ; conflit avec une clé de `hotkeys.json` → `'Conflict: "<display>" is already used by a custom map hotkey.'`. Sinon `settings.set(settingKey, accelerator)` ; `sendUpdate('System hotkey saved.')` ; `loadKeys()`. Aucune validation de **syntaxe** de l'accelerator côté main (un invalide est stocké, puis échoue à l'enregistrement avec message `Failed to register`).
- `reset-system-hotkey {actionId}` : action inconnue → warn ; sinon `settings.set(key, defaultAccelerator)` ; `sendUpdate('Hotkey reset to default.')` ; `loadKeys()` (pas de contrôle de conflit au reset).
- Équivalent Tauri : `tauri-plugin-global-shortcut`. Attention au parsing de la syntaxe `CommandOrControl+…` (à convertir) et à l'absence de support Wayland (les mêmes contraintes que ci-dessus).

---

## 7. Réseau

### 7.1 `api.js` — backend lobby

- `BASEURL = https://dbdmap.lucaservers.com` ; `REQUEST_TIMEOUT_MS = 15000` ; `MAX_MAP_PAYLOAD = 20 971 520` ; axios (JSON).
- `token` = `settings.token || ''`. `ensureRegistered()` : si token → `true`; sinon une seule tentative partagée (`registering`, remis à `null` en `finally`).
- **Register** : `GET {base}/api/register` (`responseType json`, timeout 15 s) → `{token: string, id?}` ; si `token` non-string → `false` ; sinon `settings.set('token', token)` et, si `res.data.id` truthy, `settings.set('id', id)`. Échec réseau → warn `api: register failed:` + `false` (réessayé à l'appel suivant). Appelé au `whenReady` et avant chaque `post`.
- **`post(endpoint, fields, {challenge=false})`** : `await ensureRegistered()` ; `body = {user: token, ...fields}` (clé `user` en tête, **`fields` peut l'écraser**) ; headers `content-type: application/json` ; si `challenge` → header **`l-content-sec`** = `verificationHeader(['(body)'], [body])` ; `POST {base}/api/{endpoint}` ; retourne `res.data` ; toute erreur (HTTP ≥ 400 inclus, axios) → warn `api: <endpoint> failed: <msg> <redact(fields)>` et retourne `null`. Le renderer reçoit donc `null` en cas d'échec (jamais d'exception réseau) mais une exception de validation d'arguments.
- **Endpoints** :

| IPC | Endpoint POST | Corps (`user` + …) | PoW |
|---|---|---|---|
| `lobby-create` | `createLobby` | `{}` | oui |
| `lobby-join` | `joinRoom` | `{code}` (int) | oui |
| `lobby-set-status` | `setCloseStatus` | `{id, status}` | non |
| `lobby-leave` | `leaveRoom` | `{id}` | non |
| `lobby-set-map` | `setMap` | `{id, map, type, rotation}` (`rotation` = valeur si `Number.isFinite`, sinon `0`) | non |
| `lobby-get` | `getLobbyData` | `{id}` | non |
| `lobby-custom-image` | `getLobbyCustomImage` | `{id}` | non |

Les formats de réponse sont opaques pour main (renvoyés tels quels ; le détail est consommé par `lobby.js` côté renderer — hors périmètre). `map` = chemin ou base64 selon `type`.

- **Preuve de travail** (`verificationHeader`, `computeNonce`) :
  1. `digest = sha256hex(data.join(','))` où `data = [body]` : `[body].join(',')` ⇒ `String(body)` ⇒ **`"[object Object]"`** (le corps n'est PAS sérialisé en JSON ; le digest vaut donc `sha256("[object Object]")`, constant). **À reproduire à l'identique** : le serveur attend ce digest (constante `sha256("[object Object]")`) ; ne pas « corriger » en hashant le JSON sans valider contre le serveur.
  2. `header = 'target="(body)" digest="SHA256<digest>" '` (`fields.join(',')` = `(body)` ; **pas d'espace** entre `SHA256` et le hex ; espace final).
  3. `GET {base}/api/challange?data=<encodeURIComponent(digest)>` (**orthographe `challange`**, timeout 15 s) → payload objet `{nonce, data, difficulty, token}` ; échec ou non-objet → renvoie la chaîne **`'-1'`** comme valeur du header.
  4. `computeNonce(payload)` : `nonce = payload.nonce ? String(nonce) : '0'` ; `data = payload.data ? String(data) : ''` ; `difficulty = parseInt(payload.difficulty,10)`, non fini ou `< 1` → `4` ; si `difficulty > 6` **ou** `nonce.length !== difficulty` → `null`. Boucle `answer = 0 .. 5e7-1` : si `sha256hex(data + answer).substring(0, difficulty) === nonce` → retourne `answer` (entier décimal concaténé en texte). Cède la boucle (`setImmediate`) tous les `20000` hashes (`answer % 20000 === 19999`) pour ne pas figer main (difficulté 6 ≈ 16 M hashes). Aucun résultat → `null`.
  5. `answer === null` → header `'-1'` ; sinon `header += 'token="<payload.token>" '` puis `'answer="<answer>"'`. Valeur finale : `target="(body)" digest="SHA256<hex>" token="<tok>" answer="<n>"`.
  - En Rust : exécuter dans `spawn_blocking`/thread dédié (ne pas bloquer le runtime), `sha2` ; le préfixe est comparé en **hex minuscule**.
- **`redact(obj)`** (pour logs de `fields`) : non-objet → renvoyé tel quel ; copie où `user` et `token` → `'<redacted>'`, toute valeur string de longueur `> 200` → `'<N chars>'`. Jamais logger le token ni les payloads base64.
- `isId` cf. §2.1.

### 7.2 `photo-sync.js` — catalogue de cartes

- `ASSETS_BASE = https://raw.githubusercontent.com/LucaFontanot/dbd-map-overlay/refs/heads/generated-pictures` (branche `generated-pictures`, régénérée en force-push par le workflow CI §10). `DOWNLOAD_CONCURRENCY = 4`, `DOWNLOAD_TIMEOUT_MS = 15000`.
- Catalogue : `GET {ASSETS_BASE}/images.json?t=<Date.now()>` (cache-bust). Format : tableau JSON `[{ "filePath": "maps/<Creator>/<Realm>/<Map>.png", "md5": "<hex minuscule 32>" }, …]` (sortie de `picture-hash.js`, `JSON.stringify(…, null, 2)`, `\` → `/`). Non-tableau → traité comme `[]`.
- `parseCatalogEntry(e)` : `e.filePath` et `e.md5` strings ; `filePath.replace(\\→/)` doit commencer par `maps/` ; `key = normalizePhotoKey(normalized.slice(5))` (`\`→`/`, supprime `/` de tête ; vide ⇒ rejeté) ; retourne `{key, url: e.filePath (non normalisé), md5}` sinon `null`.
- `catalogComplete = (parsed.length === raw.length)` : si une ligne est illisible, **aucune suppression** locale (elle pourrait nommer un fichier local).
- Algorithme `run()` (promesse unique partagée `running`, remise à `null` en `finally`) :
  1. `progress('Checking map catalog')`. Échec réseau → warn, `progress(null)`, `{ok:false, error: msg}`. Catalogue **vide** → warn, `progress(null)`, `{ok:false, error:'empty catalog'}` (jamais de suppression de masse).
  2. `local = computePhotoHashes(<userData>/photo)` (cache MD5, cf. §7.2.1).
  3. Suppressions (si `catalogComplete`) : pour chaque clé locale ∉ `wanted` (comparaison normalisée) → `rm(safeJoin(root,key), {force:true})` (`deleted++`, erreur loggée). Les dossiers vides restent.
  4. `toDownload` = entrées dont `localByKey[entry.key] !== entry.md5` (comparaison de chaînes exacte, hex minuscule).
  5. Pool de 4 workers (`runLimited`, file partagée) : message `progress('Updating <basename(key)> (<done+1>/<total>)')` ; `GET {ASSETS_BASE}/{entry.url}?md5={entry.md5}` (`arraybuffer`, timeout 15 s ; le `?md5=` n'est qu'un cache-buster) ; si `md5(data) !== entry.md5` → throw `md5 mismatch` (fichier local conservé, retenté au prochain sync) ; `mkdir -p` ; écrit `<target>.part` puis `rename` vers `target` (target = `safeJoin(root, key)`). Échec → `failed++`, warn. Pas de retry dans le run.
  6. `progress(null)` ; résultat `{ok:true, downloaded: toDownload.length - failed, failed, deleted}` ; log `photo-sync:` si téléchargement ou suppression ; `onSynced(result)` (recharge les realms du détecteur ; exceptions loggées `photo-sync: onSynced failed:`).
  - Aucune tentative sur erreur HTTP partielle de `images.json` (une seule requête). Pas de reprise `Range`.
- `progress(msg)` = `mainWindow.send('maps-sync-progress', msg)`.

#### 7.2.1 Cache MD5 (`UserData.computePhotoHashes(root)`)
- Fichier `<root>/.md5cache.json` : `{ "/Creator/Realm/Map.png": {"size": n, "mtimeMs": float, "md5": "…"} }`. Clé = `"/" + relative(root,file)` avec `/`.
- Lecture tolérante (ENOENT silencieux ; autre erreur → warn `get-photo-hashes: ignoring unreadable cache:`, repart de `{}`).
- Parcours récursif (`listFiles`, fichiers réguliers seulement ; dossier absent → vide). Ignore tout fichier dont le basename **commence par** `.md5cache.json` (couvre `.tmp`). `.part` **non** exclu ici (un `.part` résiduel est hashé, ne correspond à aucune clé du catalogue et est donc supprimé par la passe de suppression, sauf `catalogComplete=false`).
- Hit si `size` **et** `mtimeMs` identiques (égalité stricte de flottants) et `md5` non vide ; sinon recalcul MD5 du fichier entier (`dirty`). Écriture du cache si `dirty` **ou** si le nombre d'entrées diffère ; `mkdir -p root`, `.md5cache.json.tmp` puis `rename`. Erreur par fichier → log et ignoré.
- Retour : `{ "/Creator/Realm/Map.png": md5 }`.

### 7.3 `docs.js`
- `DOCS_BASE = https://raw.githubusercontent.com/LucaFontanot/dbd-map-overlay/master` (branche **master**, mises à jour visibles seulement après push upstream).
- Table : `privacy → TERMS%20AND%20PRIVACY.md`, `faq → FAQ.md`, `changelog → CHANGELOG.md`, `credits → CREDITS.md`.
- `GET {DOCS_BASE}/{file}` (`responseType text`, timeout 15 000 ms). Cache mémoire `Map<name, {text, at}>` TTL `10 min` (600 000 ms), par process, non persistant. Réponse `String(res.data || '')`. **Les erreurs réseau se propagent** (rejet `invoke`, pas de repli sur cache périmé). Rendu markdown+DOMPurify côté renderer (seul `v-html`).

### 7.4 Récapitulatif des hôtes
`dbdmap.lucaservers.com` (lobby), `raw.githubusercontent.com` (docs, `generated-pictures` images/catalogue), GitHub Releases (updater), + hôtes OCR (autre agent : HuggingFace, bucket PaddlePaddle, miroir `OCR_MODEL_MIRROR`). Pas de proxy configurable, pas de gestion offline particulière.

---

## 8. Système de fichiers — arborescence `<userData>`

`app.getPath('userData')` = `%APPDATA%\dbd-map` (Windows) / `$XDG_CONFIG_HOME|~/.config/dbd-map` (Linux) (nom d'app = `package.json` `name` = `dbd-map`). En Tauri choisir un `app_data_dir` identifiant ; **migration** depuis le dossier Electron à prévoir si on veut conserver réglages/cartes.

```
<userData>/
  settings-app.json            réglages (§3) ; + .tmp transitoire, .bak si corruption
  hotkeys.json                 hotkeys personnalisées (§6.1)
  photo/                       cartes officielles synchronisées (propriété exclusive de photo-sync)
    .md5cache.json             cache MD5 (+ .tmp transitoire)
    <Creator>/<Realm>/<Map>.png   (+ <file>.png.part transitoire)
  custom/                      cartes importées par l'utilisateur (à plat : <name>.png)
  ocr-models/<model-id>/inference.onnx, dict.txt     (agent OCR)
  debug-crops/                 uniquement DEBUG (détecteur)
  thumbs/                      ancien cache sharp — supprimé (rm -rf) à chaque démarrage par UserData
```
Autres chemins : logs exportés dans `app.getPath('downloads')` (repli `userData`) ; configs Stream Deck dans `~/.var/app/com.core447.StreamController/data/pages` (flatpak) ou le dossier choisi (§9). `:memory:.ses` (artefact ONNX) dans le CWD, hors périmètre.

- `listDir(kind)` : `mkdir -p` puis parcours récursif synchrone ; retourne les chemins privés du préfixe du dossier de base (séparateur natif) ; filtre `isCacheFile` (basename commence par `.md5cache.json`) et `.endsWith('.part')`. Les noms custom sont à plat par construction (`write-custom-data` interdit les séparateurs) mais `get-custom-photos` récurse quand même.
- Les cartes officielles : `Creator/Realm/Map.png` ; clé de carte logique `Creator/Realm/MapName` sans extension, insensible à la casse (matching : autre agent).

---

## 9. Stream Deck (`stream-deck.js`) — générateur de pages pour StreamController

Cible : application Linux **StreamController** (flatpak `com.core447.StreamController`). Génère des fichiers `*.json` de pages dans `<dataDir>/pages/`.

### 9.1 Entrée `streamdeck:create`
`options = {installType: 'flatpak'|'system', outputDir?: string, buttonCount, commandPrefix?, creator, realms}` :
- `buttonCount = parseInt(options.buttonCount,10)` entier ∈ [4, 64] sinon throw `The button count must be between 4 and 64.` (UI défaut : 6).
- `commandPrefix = options.commandPrefix || 'dbd-map-tool'` ; doit être `isShellSafe` (sinon `The command prefix must not contain " \` $ or \\`).
- `creator` : `isShellSafe` et sans `/` sinon `Invalid creator.`
- `installType`: `'flatpak'` → `dataDir = ~/.var/app/com.core447.StreamController/data` ; `'system'` → exige `outputDir` string tel que `path.resolve(outputDir)` ∈ `allowedDirs` (dossiers préalablement choisis via `dialog:selectDirectory`) → `dataDir = resolve(outputDir)` ; autrement throw `Pick the output directory with the Browse button first.`
- `realms: { [realm]: string[] }` (noms de fichiers cartes, **avec** extension) : filtre silencieux : `realm` doit être `isSafeFileStem` (string 1..120, sans `/ \ \0`, ne commence pas par `.`) **et** `isShellSafe` ; `maps` tableau ; chaque map `isShellSafe` et sans `/` ; realm gardé s'il reste ≥ 1 map. Aucun realm → throw `No maps found for the selected creator.`
- `isShellSafe(v)` = string non vide sans `"`, `` ` ``, `$`, `\` (refus plutôt qu'échappement).

### 9.2 Chemins
- `pagesDir = <dataDir>/pages` (créé `mkdir -p`).
- `iconsDir` : flatpak → `<dataDir>/icons/com_axolotlmaid_FontAwesomeIcons/icons/white` ; system → `<dataDir>/icons/white`. Icônes référencées : `arrow-left.svg`, `arrow-right.svg` (fournies par un plugin tiers, non écrites par l'app).
- Écriture : pour chaque `(fileName, config)` → `writeFile(<pagesDir>/<fileName>, JSON.stringify(config, null, 2))` (écrase, pas de tmp) ; garde `isInside(pagesDir, target)` (`relative` non vide, ne commence pas par `..`, non absolu) sinon throw `Refusing to write <file>`. Retour `{pages: nbFichiers, dir: pagesDir}`.

### 9.3 Géométrie et pagination (`buildPages`)
- `cols = ceil(sqrt(buttonCount))` ; `position(i) = "${i % cols}x${floor(i / cols)}"` (clé `colxrow`, colonne d'abord).
- Pages principales : un bouton par realm (ordre `Object.keys(realms)`), `perMain = buttonCount - 2` ; `mainPages = ceil(nbRealms / perMain)` ; nom : page 0 → `DeadByDaylight.json`, page `p>0` → `DeadByDaylight_page{p+1}.json`. Si `mainPages > 1` : bouton précédent à `position(buttonCount-2)` (si `p>0`, flèche gauche → page `p-1`), bouton suivant à `position(buttonCount-1)` (si `p<mainPages-1`, flèche droite → page `p+1`).
- Pages de realm : `perRealm = buttonCount - 3` ; `realmPages = ceil(maps.length / perRealm)` ; fichier `{realm}_page{p+1}.json` ; bouton « retour » (flèche gauche vers `DeadByDaylight.json`, **toujours la 1ʳᵉ page principale**) à `position(buttonCount-1)` ; si `realmPages > 1` : précédent `position(buttonCount-3)` (si `p>0` → `{realm}_page{p}.json`), suivant `position(buttonCount-2)` (si non dernière → `{realm}_page{p+2}.json`). Les cartes occupent `position(0..perRealm-1)`. Pas de dédoublonnage de noms de fichiers (un realm nommé `DeadByDaylight`… collisionnerait, non géré).
- `realm_page1.json` cible des boutons realm : `changePage('${realm}_page1.json')`.

### 9.4 Format JSON exact
Fichier de page : `{ "keys": { "<col>x<row>": <bouton>, … } }`.

Bouton realm / carte (`labelButton(label, action)`) :
```json
{ "states": { "0": {
    "labels": <createLabels(label)>,
    "actions": [ <action> ],
    "image-control-action": null,
    "label-control-actions": [0, 0, 0],
    "background-control-action": 0,
    "media": { "path": null }
} } }
```
Bouton navigation (`navButton(icon, target)`) :
```json
{ "states": { "0": {
    "media": { "path": "<iconsDir>/<icon>" },
    "actions": [ <changePage(target)> ],
    "image-control-action": 0,
    "label-control-actions": [0, 0, 0],
    "background-control-action": 0
} } }
```
Actions :
- `changePage(target)` : `{"id":"com_core447_DeckPlugin::ChangePage","settings":{"selected_page":"<pagesDir>/<target>","deck_number":null}}` (chemin **absolu** via `pagePath`).
- Carte : `{"id":"com_core447_OSPlugin::RunCommand","settings":{"command":"\"<commandPrefix>\" show-map=\"<creator>/<realm>/<mapName>\""}}` — `mapName` **avec extension** (`Map.png`), tel que reçu ; le renderer résout `Creator/Realm/Map.png` → carte via `external-map-command`.

`createLabels(text)` : retire l'extension (`replace(/\.[^/.]+$/, '')`) ; `words = split(' ')` ; 1 mot → `{center:{text:w0}}` ; 2 → `{top:{text:w0}, center:{text:w1}}` ; ≥3 → `{top:{text:w0}, center:{text: words[1..n-2].join(' ')}, bottom:{text: w_last}}`. (`label` d'un realm n'a pas d'extension à retirer — le regex retirerait pourtant un éventuel `.xxx` final.)

Test de référence (`main-modules.test`) : `buttonCount 6`, realms `{R1:['Map One.png'], R2:['A.png','B.png','C.png','D.png']}` → fichiers `DeadByDaylight.json`, `R1_page1.json`, `R2_page1.json`, `R2_page2.json` ; commande contient `\"dbd-map-tool\" show-map=\"Me/R1/Map One.png\"` ; `R2_page1` pointe vers `/p/R2_page2.json`.

Le binaire lancé par le bouton est le **même exécutable** (second instance, §1), d'où le préfixe configurable (`dbd-map-tool` par défaut ; AppImage/flatpak le surchargent).

---

## 10. Tray, logs, CI, packaging

### 10.1 Tray (`tray.js`)
- Icône `<root>/src/images/icon.png` ; absente → log `Tray icon not found at path:` et pas de tray. Tooltip `DBD Map Overlay`. `create()` idempotent (réutilise si `tray` existe et non détruite). Créé à `whenReady`, détruit à `before-quit`.
- Menu contextuel : `Show App` (→ `mainWindow.show()` + `focus()`), séparateur, `Quit` (`app.isQuiting = true; app.quit()`).
- `double-click` → show + focus. `click` → bascule : `isVisible() ? hide() : show()`. Windows : garde anti-double déclenchement (`click` est émis pour les deux moitiés d'un double-clic) : si `_clickTimer` actif → ignore ; sinon pose un timer de `400 ms` (puis `null`) **et** bascule ; le double-clic fait donc hide puis show/focus.
- Le tray est la seule porte de retour quand `minimizeToTray` a caché la fenêtre.

### 10.2 Logs (`logs.js`)
- `createLogBuffer({max=5000, maxLineLength=1000})` : ligne = `"<ISO 8601 UTC ms>Z [<level>] <util.format(...args)>"` ; si `> maxLineLength` → `line.slice(0,maxLineLength) + "... [truncated <n> chars]"` ; FIFO : au-delà de `max`, supprime les plus anciennes (`splice`). `lines()` = copie.
- `installConsoleCapture()` (idempotent pour `console`) enveloppe `log, info, warn, error, debug` : pousse dans le buffer (try/catch muet) puis appelle l'original (sortie console inchangée). Niveaux : nom de la méthode.
- Rust : équivalent `tracing` layer + `VecDeque<String>` (5000) ; format `util.format` (substitutions `%s %d %o`, objets via `util.inspect`) non reproductible tel quel — seul le format d'en-tête de ligne est contractuel.
- `logs:save(rendererLog)` : tronque à 2 097 152 derniers caractères ; `report = buildReport(...)` :
```
DBD Map Overlay <app.getVersion()> debug log, <ISO now>
Platform: <process.platform> <os.release()> <process.arch>, Electron <versions.electron|'-'>
Settings: <JSON.stringify({mapDetection, ocrLanguage, endgameDetection, detectInCustoms, preferredCreator})>

===== Main process =====
<lignes du ring buffer>

===== Window =====
<rendererLog | "(empty)">
<fin: chaîne vide => '\n' terminal>
```
  (jointure par `\n`) ; clés absentes → `undefined` omises par `JSON.stringify`. Jamais le token ni l'id (`REPORTED_SETTINGS` en liste blanche).
  Fichier : `<downloads>/dbd-map-overlay-log-<ISO avec ':' et '.' → '-'>.txt` (ex. `dbd-map-overlay-log-2026-10-23T12-00-00-000Z.txt`) ; `mkdir -p` du dossier ; repli `userData` si `getPath('downloads')` échoue ; écriture UTF-8 ; log `logs: debug log saved to <file>` ; `shell.showItemInFolder(file)` ; retourne le chemin. Pas de `<a download>` (dialogue Electron caché derrière un jeu plein écran).
- Buffer renderer : ring de 2000 entrées × ≤ 500 car. (côté `logger.js`).

### 10.3 Utilitaires
`ensureDirectoryExistence(file)` = `mkdir -p dirname` (retourne bool), `deleteDirectoryContents`, `getFilesFromDir` (récursif sync), `isHttpUrl` (`new URL`, protocole `http:`/`https:`).

### 10.4 CI / packaging
- `.github/workflows/images-deploy.yml` (nom « Release images ») : `on: push` branche `master` ; job `ubuntu-latest` : checkout@v2, Node 20, `node picture-hash.js > images.json`, `git checkout -B generated-pictures`, supprime tout sauf `maps*`, `images.json`, `.git` (`git rm -r`), `git add maps/* images.json`, commit `Add generated files`, `git push origin generated-pictures --force` (`GITHUB_TOKEN`). **C'est ce qui publie `images.json` + `maps/` consommés par photo-sync.**
- `picture-hash.js` : parcourt `<racine>/maps` récursivement, sortie console JSON `[ {filePath: "maps/…" (relatif, `/`), md5} ]` (MD5 hex du fichier). Ordre = ordre `readdirSync` (alphabétique OS), indent 2.
- `release.yml.disabled` : désactivé (le trigger est commenté) ; release manuelle `yarn publish`. Contenu : ubuntu-22.04 + wine + `npm run build` + `scripts/release.sh` (absent du dépôt). Ne pas porter.
- `scripts/prebuild.sh` : télécharge hors-plateforme (a) sharp win32 (`@img/sharp-win32-x64`, `@img/sharp-libvips-win32-x64` via `npm pack`), (b) binaires `node-screenshots` NAPI-RS (version `0.2.8`, triples win32 x64/ia32/arm64, linux x64 gnu/musl, arm64 gnu, darwin) depuis `https://registry.npmjs.org/<pkg>/-/<pkg>-0.2.8.tgz`, extrait `package/node-screenshots.<triple>.node` dans `node_modules/node-screenshots`. Saute la plateforme courante / les fichiers déjà présents. Sans objet avec Rust (compilation croisée `cargo`/CI matrix) ; ne sert qu'à Electron.
- electron-builder : `productName "Dbd Map Overlay"`, `appId com.github.lucafontanot.dbdmapoverlay`, `desktopName dbd-map.desktop`, linux `category: Game` (catégorie freedesktop principale ; `Games` échoue à `desktop-file-validate`), `syncDesktopName: true`, nsis `oneClick:false` + `allowToChangeInstallationDirectory:true`. Tauri : `tauri.conf.json` `bundle.linux.deb/rpm/appimage`, `category: "Game"`.

---

## 11. Version et identité
`app-info.version` = `package.json` `version` (1.7.2), lue depuis ce fichier et **pas** `app.getVersion()` (qui renvoie la version d'Electron en `npm start`). Dans le rapport de log, `app.getVersion()` est utilisé. Nom d'app `dbd-map` (détermine `userData`).

---

## 12. Pièges / décisions documentées (AGENTS.md, périmètre shell)

1. **Renderer non fiable** : `contextIsolation`, `sandbox`, `nodeIntegration:false`, CSP, `window.dbd` seul. Tout nouveau canal IPC = liste blanche preload **et** validation main. Réseau (lobby, catalogue, docs) en main ; CSP `connect-src 'self'`.
2. **Réglages — une clé à la fois** : l'ancien `save-settings` (objet entier) laissait un renderer périmé écraser `overlayX/Y`, hotkeys, `mapDetection`. Désormais `set-setting(key,value)` + `RENDERER_WRITABLE`, `token` jamais envoyé, rafraîchissement par `settings-updated`. Écritures disque debouncées 250 ms (tmp+rename), flush sur `will-quit`, fichier corrompu → `.bak` + défauts. Le renderer lit avec `??` et compare `=== true`/`!== false` (un `false` sauvegardé reste `false`).
3. **`safeJoin`** pour tout chemin IPC/protocole sous userData (`map-change`, custom data, `dbd-img://`) ; `lockDownWebContents` sur chaque fenêtre (http(s) → navigateur, toujours `deny`, `will-navigate` bloqué). `write-custom-data` : `<nom>.png` sans séparateur, ≤ 20 Mo, parsable par image-size. Stream Deck : noms realm/map vérifiés (shell), écriture seulement dans le dossier flatpak ou un dossier choisi via `dialog:selectDirectory`. `map`/`rotation` du lobby validés côté renderer (`catalog.resolveLocalMapPath`). Ne jamais logger token ni base64 (`redact`).
4. **Logs** : export via `logs:save` dans Téléchargements puis révélation dans l'explorateur ; jamais `<a download>` (dialogue d'enregistrement caché derrière un jeu plein écran → « pas de fichier ») ; les logs du détecteur vivent en main.
5. **Flux `map-change`** : base64 ou chemin ; compteur pour jeter les requêtes périmées ; octets bruts `Uint8Array` (pas base64) vers overlay/OBS ; `ObsWindow` rejoue le dernier message au `did-finish-load` (sinon une carte envoyée pendant l'ouverture serait perdue). Compteur OBS indépendant (l'aperçu ne doit ni fuiter vers le stream ni invalider une vraie mise à jour OBS).
6. **Canaux de sélection** : `show-map-command` = pick détecteur (`fromDetector:true`, le détecteur continue) ; `external-map-command` = Stream Deck / `show-map=` (pick utilisateur). Les deux gèrent un `findClosestMapMatch` nul et attendent `catalog.whenLoaded()` (une commande arrivée pendant la sync de démarrage n'est plus perdue).
7. **Sizing overlay** : un seul `setBounds` (jamais `setSize`+`setPosition`), pas de padding, `layout{box,align}` + `#frame` collé au bord ; `overlayArea` = `bounds` sur Linux multi-écrans (issue #32). Les glides 0/100 et presets doivent atteindre le coin exact.
8. **Wayland** : détecté au démarrage, relance avec `--ozone-platform=x11` ; `moved` n'existe pas sous Linux (d'où l'écoute de `move` debouncée 300 ms) ; drag non supporté sous Wayland (d'où glide %).
9. **Windows toujours-au-dessus** : `screen-saver` ignoré → `pop-up-menu` (`HWND_TOPMOST`) + ré-assertion toutes les 1000 ms.
10. **Instance unique** : `requestSingleInstanceLock` ; la 2ᵉ instance transmet `argv` (`show-map=…`) à la première puis quitte ; dialogue « already running » seulement si `argv.length <= 1` (dev `electron index.js` atterrit aussi ici avec argv 2 — log pour expliquer la sortie silencieuse). `show-map=` sert aux boutons Stream Deck.
11. **Photo sync** : catalogue vide/illisible ne supprime jamais ; lignes illisibles ⇒ pas de suppression ; MD5 vérifié avant remplacement ; `.part`+rename ; 4 téléchargements en parallèle ; ensuite `reloadRealms()` pour que les realms du 1er lancement soient connus sans redémarrage ; `custom` vs standard déterminé par la source (`catalog.typeOf`). Cache MD5 caché des listings.
12. **Miniatures** : construites au démarrage côté renderer (`createImageBitmap` → WebP 480 px, 4 en parallèle, ~6 s pour 225 cartes), jamais les images pleine taille (jusqu'à 3840 px) dans la galerie ; `dbd-img://` sert les fichiers complets (`?v=<customVersion>` pour les customs). **Pas de sharp dans Electron sous Linux** (conflit GLib → SIGTRAP) — sans objet en Rust, mais le redimensionnement/miniatures sont à re-décider (crate `image`/`fast_image_resize` côté Rust ou garder le canvas du front).
13. **Docs** : récupérées depuis `master` GitHub à l'exécution (cache 10 min) ; une modif de doc n'atteint les utilisateurs qu'après push de master. `build.files` exclut `**/*.md`.
14. **Détection** (transport uniquement) : le switch « Auto-detect » (`mapDetection`) est maître dans les deux modes ; `detect-map` n'est enregistré qu'en mode `keybind` (un raccourci global avale la touche du jeu et masquerait une hotkey carte) ; changement de `detectionMode` ⇒ `loadKeys()` ; `ocrLanguage === 'all'` bloque l'auto-start et remet `mapDetection=false`.
15. **PoW** : difficulté plafonnée (`MAX_DIFFICULTY=6`, `MAX_ITERATIONS=5e7`) contre un challenge hostile ; calcul découpé pour ne pas figer main ; `nonce.length` doit égaler `difficulty` ; échec → header `'-1'` (la requête part quand même avec ce header). Faute d'orthographe `challange` et digest `"[object Object]"` : bugs historiques **figés par compatibilité serveur**.
16. **Updater** : `before-quit` pose `isQuiting` pour ne pas bloquer `quitAndInstall` ; `app.getVersion()` ≠ version appli en dev, d'où `package.json`.
17. **Linux** : `build.linux.category` = `Game` (singulier) ; bruit console GLib supprimé par `log-level 3`.
18. **`index.js` garde-fous divers** : `window-all-closed` quitte (sauf darwin) ; `activate` recrée les fenêtres (macOS) ; `createWindow()` rappelé sans doublons grâce à l'idempotence de `show()`/`create()`.

### Écarts / bizarreries à décider lors du portage (non documentés en amont)
- Hotkeys enregistrées seulement après le premier `load-hotkeys` du renderer (aucun enregistrement au boot main).
- `save-hotkeys` bloque un conflit avec `detect-map` même hors mode keybind, alors que l'enregistrement le saute ; `save-system-hotkey` ne valide pas la syntaxe.
- `hotkeys.json` écrit sans tmp+rename (contrairement aux réglages) ; `write-custom-data` idem.
- `second-instance` ne focus pas la fenêtre ; aucune validation du contenu de `show-map=` côté main.
- `get-dir-photos` retourne des séparateurs natifs (le renderer normalise) : en Rust normaliser vers `/` et adapter le front, ou garder `\` sous Windows.
- `settings.set` émet `change` même pour une valeur inchangée ; `settings-updated` est donc diffusé à chaque slider/drag (2 messages par déplacement overlay : X puis Y).
- Dev updater : `dev-app-update.yml` référencé mais absent du dépôt.
