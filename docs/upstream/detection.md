# Détection automatique de map — spécification d'upstream (JS) pour portage Rust

Source : `F:\Git\dbd-map-overlay-upstream` (Electron, `LucaFontanot/dbd-map-overlay`, v1.7.2, HEAD `8b0f9ad`). Lecture seule.
Périmètre : tout sauf le moteur OCR (`src/core/ocr/*`), `map-match.js`, `realm-catalog.js`, `fallback-realms.js` (seulement leurs signatures d'appel, §11.6).

Convention de références : `fichier:ligne` relatifs à `src/core/` (sauf mention). « JS-len » = `String.length` JS = unités UTF-16 (voir §16).

---

## 0. Carte des fichiers

| Fichier | Lignes | Rôle |
|---|---|---|
| `map-detector.js` | 545 | Orchestrateur (Electron) : i18n, realms, capture fenêtre, câblage deps, IPC, cycle de vie, statut modèles OCR |
| `map-detector/detection-state-machine.js` | 288 | Boucle IDLE → HUNTING → MATCH_ACTIVE (mode `automatic`) |
| `map-detector/screen-state.js` | 101 | `hasFilledProgressBar(frame)` : détection de barre de chargement (pixels) |
| `map-detector/endgame-detector.js` | 62 | Lecture du bouton « CONTINUE » (écran de fin) |
| `map-detector/lobby-classifier.js` | 69 | Lobby custom ou public (roster de noms, haut-droite) |
| `map-detector/ocr-matcher.js` | 120 | Lignes OCR → `{realm, map}` (exact / normalisé / sous-chaîne / flou) |
| `map-detector/keybind-detector.js` | 110 | Mode `keybind` : rafale de lectures sur appui hotkey |
| `map-detector/rois.js` | 13 | `MAP_NAME_ROI` |
| `scripts/detector-test.js` | 134 | Test bout-en-bout sous Electron, frames scriptées |
| `test/map-detector/*.test.js` | 8 fichiers | Voir §14 |

Flux (mode `automatic`) :

```
captureFrame() ──► hasFilledProgressBar(frame)      [pixels, sans OCR]
        │               │
        │         IDLE ─┴─(2 barres consécutives)─► HUNTING ─(2 lectures identiques)─► MATCH_ACTIVE
        │                                              │  recognizeMapText(frame) = OCR(MAP_NAME_ROI) → lignes → OcrMatcher.matchLines
        │                                              └─(timeout)──────────────────────────► MATCH_ACTIVE
        └── MATCH_ACTIVE: detectEndgame(frame) (OCR ROI coin bas-droit) / barre → onMatchEnded / HUNTING
                      onMapDetected(key) ──► IPC 'show-map-command'   onMatchEnded(reason) ──► IPC 'map-detector-clear'
```

---

## 1. Interfaces externes (IPC, réglages, hotkey)

### 1.1 IPC main ← renderer (`ipcMain.handle`, `map-detector.js:243-246`)

| Canal | Args | Retour | Effet |
|---|---|---|---|
| `map-detector-status` | — | `bool` = `!!(stateMachine \|\| keybindDetector)` | « la détection tourne (quel que soit le mode) » |
| `map-detector-reload-realms` | — | `undefined` (retour de `_loadRealmKeys`) | rescanne `<userData>/photo` pour les realms. **Géré en main mais absent de l'allow-list du preload** (`preload.js:27-29` n'expose que `status`, `start-automatic`, `stop-automatic`) : inaccessible au renderer ; le vrai déclencheur est `PhotoSync.onSynced` |
| `map-detector-start-automatic` | — | `Promise<void>` | `startAutomatic()` (§11) |
| `map-detector-stop-automatic` | — | `Promise<void>` | `stopAutomatic()` (§11) |

Appel direct (pas IPC) : `PhotoSync` `onSynced` → `mapDetector.reloadRealms()` (`index.js:97`) ; `main-window.js:114` : tout changement de map **non** `fromDetector` et non `preview` appelle `mapDetector.stop()` → `stateMachine.releaseOverlay()` ; hotkey `detect-map` → `mapDetector.triggerKeybindDetection()` (`hotkeys.js:231`).

### 1.2 Événements main → renderer (`mainWindow.send(event, ...data)`, ignoré si fenêtre détruite)

| Événement | Payload | Émis par | Effet renderer (`player.js:172-216`, `detection.js`) |
|---|---|---|---|
| `show-map-command` | `string` = `detectionKey.replace(/'/g,'').trim()` ; `detectionKey` = `"<Realm>/<Map>"` ou `"<Map>"` (noms anglais des clés i18n). **Seule l'apostrophe ASCII U+0027 est retirée** (pas `’` U+2019) | SM `onMapDetected` (`map-detector.js:318-322`), Keybind `onMapDetected` (`:366-370`) | `catalog.findClosestMapMatch(key)` → `sendMap(path, type, fromDetector=true, …)` ; sinon log `show-map-command::no-match` |
| `map-detector-clear` | `string` raison (ex. `end screen confident read: "CONTINUE" (0.99)`) | SM `onMatchEnded` (`:323-332`) | log debug + efface l'overlay (`sendMap('')`) |
| `map-detector-model-status` | `{state:'downloading'\|'ready'\|'error', code?, modelId?, receivedBytes?, totalBytes?, message}` | `_sendModelStatus` (`:267`) | affichage statut modèle ; `ready` effacé après 4 s |
| `map-detector-keybind-status` | `{state:'scanning'}` / `{state:'matched', key, reads}` / `{state:'not-found', reason, reads?}` | Keybind `onStatus`, `triggerKeybindDetection` | snackbar : `scanning` → « Detecting map… » (info, 3000 ms) ; `not-found` → « No map detected: <reason> » |

Codes d'erreur `map-detector-model-status.code` (`_sendModelError`, `:272-286`) : `OCR_NATIVE_LOAD_FAILED`, `OCR_MODEL_DOWNLOAD_FAILED`, `OCR_MODEL_CORRUPT`, `OCR_WORKER_FAILED`, sinon `OCR_ERROR` (message générique `The OCR engine failed (<msg>).`). Messages verbatim :
- NATIVE_LOAD_FAILED : `The OCR engine could not start on this system (${err.message}). On Windows, install the latest Microsoft Visual C++ Redistributable (x64) and restart the app.`
- MODEL_DOWNLOAD_FAILED : `Could not download the OCR model for your game language (${err.message}). Detection will stay off until the download succeeds — check your connection and toggle auto-detect again.`
- WORKER_FAILED : `The OCR engine stopped unexpectedly (${err.message}). Toggle auto-detect to restart it.`
- MODEL_CORRUPT : `The OCR model on disk was damaged and has been removed (${err.message}). It will be downloaded again — toggle auto-detect to retry.`
- progression : `{state:'downloading', modelId, receivedBytes, totalBytes, message:"Downloading the ${modelId} OCR model… ${round(received/(total||1)*100)}%"}`, **throttlée à 500 ms** (`_lastModelStatusAt`, `:94-95`) ; log console à chaque callback.
- `_noteOcrWorking()` : si le dernier statut envoyé était `'error'` et qu'un appel OCR réussit → envoie `{state:'ready', message:'OCR models ready.'}` (`:289-293`).

### 1.3 Réglages lus (`settings.get(key)` ; défauts `settings.js:15-36`, validation `:59-64`)

| Clé | Défaut | Lu où / quand | Effet |
|---|---|---|---|
| `mapDetection` | `false` | `index.js:100` au démarrage ; renderer (`detection.js`) | maître on/off (switch « Auto-detect »). Au démarrage : `true` + `ocrLanguage != 'all'` → `startAutomatic()` ; `true` + `'all'` → log + `settings.set('mapDetection', false)` |
| `ocrLanguage` | `'all'` | `_language()` (`:250`) : `(get('ocrLanguage') \|\| 'all').trim()`, **relu à chaque appel OCR** (callback passé à `OcrService`) | code langue type tesseract (`eng`, `deu`, `rus`, `chi_tra`…) → modèle de reco (hors périmètre). `'all'` = essaie tous les groupes ; bloqué par l'UI pour l'auto-start |
| `detectionMode` | `'automatic'` | `_mode()` (`:355`) : `=== 'keybind' ? 'keybind' : 'automatic'` ; valeurs valides `'automatic'\|'keybind'` | choisit state machine vs KeybindDetector ; enregistre le hotkey `detect-map` seulement en `keybind` ; changement → renderer fait stop+start si en cours |
| `detectInCustoms` | `true` | `detectInCustoms: () => get('detectInCustoms') !== false` (`:333`) | `true` (ou clé absente/null) : détecter aussi les customs, pas d'OCR roster. `false` : lobby classé custom → pas d'OCR map, MATCH_ACTIVE « skip » (§6.4) |
| `endgameDetection` | `false` | `endgameEnabled: () => get('endgameDetection') === true` (`:334`) | opt-in : OCR « CONTINUE » + effacement sur barre mid-match (§6.4/§7). Off : la map reste jusqu'à remplacement |
| `hotkeyDetectMap` | `'F8'` | `hotkeys.js` | accélérateur du hotkey global `detect-map` (enregistré **seulement** en mode `keybind`) |
| `preferredCreator` | `''` | renderer | résolution du chemin de l'image ; hors détecteur |

Prise en compte : `detectInCustoms` et `endgameDetection` sont relus **à chaque tick** (callbacks) → effet immédiat sans redémarrage. `ocrLanguage` est relu à chaque appel OCR par `OcrService`, mais le renderer fait stop+start (`detection.js` `setLanguage`/`restartIfRunning`) pour libérer/recharger les sessions ; `detectionMode` n'est lu qu'au démarrage (`startAutomatic`) → `setMode` fait stop+start si la détection tourne.

Prérequis UI : switch « Auto-detect » = maître **dans les deux modes** (keybind aussi). `detectionMode=keybind` + switch off → appui hotkey → `not-found` « Auto-detect is off, turn on the switch in the top bar ».

---

## 2. Capture d'écran (`map-detector.js:49-54, 445-499`)

- Lib : `node-screenshots` (`Window.all()`, `window.title()`, `window.captureImage()`, `image.toRaw()`, `image.width/height`). **Capture de la fenêtre** (pas d'un moniteur ; aucun choix de moniteur, le réglage `monitor` ne concerne que l'overlay). Aucune vérification du process/classe.
- Critère fenêtre (`isDbdTitle`, `:51-54`) : `title.toLowerCase()` contient `'deadbydaylight'` **ou** `'dead by daylight'` (sous-chaîne, insensible à la casse) ; `title` null → `''`. Première fenêtre de `Window.all()` qui matche (ordre d'énumération de l'OS). Les titres des fenêtres de l'app (`DBD Map Overlay`, `DBD Map Overlay for OBS`) ne matchent pas.
- Cache `_dbdWindow` : réutilisé tant que `title()` ne lève pas et matche encore ; sinon `null` + ré-énumération. `captureImage()` qui lève → `_dbdWindow = null`, log `DBD window capture failed (<msg>)`, retourne `null` (réessai au tick suivant). Aucune fenêtre → `null`.
- Logs dédupliqués (`_logCapture(state,msg)` n'écrit que si `state` change) : états `'missing'` (liste des titres : `DBD window not found among N window(s): t1, t2…` avec `[untitled]`/`[unknown]`), `'error'`, `'ok:<W>x<H>'` (`capturing DBD window "<title>" (<W>x<H>), first capture took N ms`).
- Format de frame retourné : `{data: Buffer RGBA 8 bits (4 canaux, row-major, sans padding), width, height, channels: 4}`. Taille = taille de la fenêtre (les fixtures sont en 3840×2160 et 7680×4320). Pas de PNG intermédiaire. Les tests passent aussi des `Buffer` PNG (même sémantique, décodés).
- Fréquence : pilotée par la state machine (§6.1) : IDLE 1500 ms, HUNTING 350 ms (1000 ms en backoff / pendant que la barre est visible), MATCH_ACTIVE 2500 ms ; mode keybind : 400 ms pendant ≤ 8 s uniquement après appui.
- `DEBUG=true` (env) : `_saveDebugCrop` écrit le crop OCR (ROI) en PNG dans `<userData>/debug-crops/<ISO-timestamp ':'/'.'→'-'>-<suffix>.png` (`suffix` = `crop` ou `endgame-crop`) ; logs de durée de capture. Non fonctionnel pour le port.

---

## 3. ROIs et `cropRect`

### 3.1 Constantes ROI (fractions de la frame)

| Nom | Valeur | Fichier:ligne |
|---|---|---|
| `MAP_NAME_ROI` | `{x:0, y:0.65, width:0.85, height:0.30}` | `rois.js:11` |
| `ROI` endgame (`ROI_X_START_FRAC=0.75`, `ROI_Y_START_FRAC=0.90`) | `{x:0.75, y:0.90, width:1-0.75, height:1-0.90}` | `endgame-detector.js:7-14` |
| `ROI` lobby (`ROI_X_START_FRAC=0.85`, `ROI_Y_END_FRAC=0.45`) | `{x:0.85, y:0, width:1-0.85, height:0.45}` | `lobby-classifier.js:8-15` |
| zone scan barre | y ≥ 0.75·H ; x ∈ [0.15·W, 0.85·W[ | `screen-state.js:5-7` |

Commentaire d'origine `MAP_NAME_ROI` : largeur 85 % car un crop plus étroit coupe les titres longs qui passent sur 2 lignes à UI Scale élevé (« Raccoon City Police Station » = 1 ligne à 70 %, 2 à 100 %). Endgame : le bouton « CONTINUE » est dans le coin bas-droit de toutes les pages post-match (apparaît avant le titre de page). Lobby : x ≥ 0.85 évite un nameplate in-scene plus à gauche ; y ≤ 0.45 car la fin du roster descend à ~0.39 quand le bloc de loadout est plus rempli.

**Attention flottants** : `1-0.90 = 0.09999999999999998`, `1-0.85 = 0.15000000000000002`, `1-0.75 = 0.25` (f64). À reproduire tel quel (`1.0 - 0.9`) car `round()` en dépend aux cas limites.

### 3.2 `cropRect(W, H, roi)` (`ocr/frame.js:52-66`, hors périmètre mais requis par tous les ROI)

```
clamp01(v) = min(max(v || 0, 0), 1)
x = clamp01(roi.x); y = clamp01(roi.y)
bw = roi.width  ?? (1 - x)      // défaut : reste de la frame
bh = roi.height ?? (1 - y)
left = min(floor(W*x), max(0, W-1))
top  = min(floor(H*y), max(0, H-1))
width  = max(1, min(round(W*bw), W - left))
height = max(1, min(round(H*bh), H - top))
```
`round` = `Math.round` (arrondi demi vers +∞). Origine arrondie vers le bas, taille clampée au reste de la frame : arrondir les deux débordait de 1 px à 1366 de large (`sharp: bad extract area`, a bloqué l'endgame detector).

Rectangles résultants (calculés avec cette fonction) :

| Frame | MAP_NAME_ROI (left,top,w,h) | ENDGAME ROI | LOBBY ROI |
|---|---|---|---|
| 1920×1080 | 0,702,1632,324 | 1440,972,480,108 | 1632,0,288,486 |
| 2560×1440 | 0,936,2176,432 | 1920,1296,640,144 | 2176,0,384,648 |
| 3840×2160 | 0,1404,3264,648 | 2880,1944,960,216 | 3264,0,576,972 |
| 1366×768 | 0,499,1161,230 | 1024,691,342,77 | 1161,0,205,346 |
| 7680×4320 | 0,2808,6528,1296 | 5760,3888,1920,432 | 6528,0,1152,1944 |

---

## 4. `screen-state.js` — `hasFilledProgressBar(frame) -> Promise<bool>`

Dépendances : `frameSize(frame)`, `toSharp(frame)` (`ocr/frame.js`). Pur, sans effet de bord. Appelé à **chaque tick** (IDLE, HUNTING, MATCH_ACTIVE) : ne décoder que la bande scannée.

### 4.1 Constantes (`screen-state.js`)

| Nom | Valeur | Ligne | Rôle |
|---|---|---|---|
| `BAR_SCAN_Y_START_FRAC` | 0.75 | 5 | scan des 25 % bas |
| `BAR_SCAN_X_START_FRAC` | 0.15 | 6 | |
| `BAR_SCAN_X_END_FRAC` | 0.85 | 7 | 70 % central |
| `BAR_BRIGHT_PIXEL_THRESHOLD` | 40 | 8 | luma 0-255 ; **strictement supérieur** = « rempli » |
| `BAR_MIN_FILL_FRAC` | 0.20 | 16 | « plus fine barre réelle observée : 0.29 » |
| `BAR_MAX_FILL_FRAC` | 0.60 | 17 | « plus large observée : 0.50 ; dividers menu/HUD : 0.72-1.00 » |
| `BAR_MIN_ISOLATION_CONTRAST` | 0.18 | 18 | |
| `ISOLATION_OFFSET_FRAC` | 0.015 | 23 | de H |
| `ISOLATION_BAND_FRAC` | 0.004 | 24 | de H |
| `PLATEAU_STABILITY_RATIO` | 0.6 | 36 | séparait toutes les vraies barres (0.65-1.5 % de H) des lignes de texte (< 0.4 %) |
| `PLATEAU_MIN_HEIGHT_FRAC` | 0.005 | 37 | de H |
| plancher offset / band / plateau | `max(3,…)` / `max(2,…)` / `max(2,…)` | 84, 85, 98 | |

### 4.2 Algorithme

```
fn has_filled_progress_bar(frame) -> bool:
    (W, H) = size(frame)
    yStart = floor(H * 0.75)
    xStart = floor(W * 0.15)
    xEnd   = floor(W * 0.85)
    rowWidth = xEnd - xStart
    if rowWidth <= 0 or H - yStart <= 0: return false

    // sous-image [xStart, yStart, rowWidth, H-yStart] -> gris 8 bits, 1 canal (voir 4.3)
    grey = greyscale(crop(frame, xStart, yStart, rowWidth, H - yStart))

    nrows = H - yStart
    fracs[row] = (nombre de x dans [0,rowWidth) tels que grey[row][x] > 40) / rowWidth    // f64

    peakIdx = premier indice du maximum de fracs   // comparaison stricte ">" : premier gagne en cas d'égalité
    peak = fracs[peakIdx]
    if peak < 0.20 or peak > 0.60: return false                 // bornes fill inclusives (rejet si <0.20 ou >0.60)

    offset = max(3, round(H * 0.015))
    band   = max(2, round(H * 0.004))
    nearby = fracs[ max(0, peakIdx-offset-band) .. max(0, peakIdx-offset) )         // slice [a,b[
           ++ fracs[ min(nrows, peakIdx+offset) .. min(nrows, peakIdx+offset+band) )
    avgNearby = nearby.is_empty ? 0 : mean(nearby)
    if peak - avgNearby < 0.18: return false                    // isolation

    th = peak * 0.6
    lo = hi = peakIdx
    while lo > 0        and fracs[lo-1] >= th: lo -= 1          // >= (inclusif)
    while hi < nrows-1  and fracs[hi+1] >= th: hi += 1
    plateauRows = hi - lo + 1
    return plateauRows >= max(2, round(H * 0.005))
```
`round` = `Math.round`. Note : `H` est la hauteur de la **frame entière** (pas de la bande) pour offset/band/plateau min. Exemples 2160 px : offset 32, band 9, plateau min 11 ; 4320 px : 65, 17, 22 ; 1080 px : 16, 4, 5 (round(5.4)).

### 4.3 Conversion en gris — **point critique de portage**

`toSharp(frame).extract(...).greyscale().raw()` (sharp/libvips) n'est **pas** une luma directe sur les octets sRGB. Mesuré (sharp 0.35.6 / libvips 8.18.8 ; upstream déclare `^0.34.5`, même formule) : **luminance linéaire Rec.709 ré-encodée en gamma sRGB, canal alpha ignoré (non prémultiplié), sortie 1 canal, arrondi au plus proche** :

```
lin(v) = (v/255 <= 0.04045) ? (v/255)/12.92 : ((v/255 + 0.055)/1.055)^2.4
Y      = 0.2126*lin(R) + 0.7152*lin(G) + 0.0722*lin(B)
enc(Y) = 255 * (Y <= 0.0031308 ? 12.92*Y : 1.055*Y^(1/2.4) - 0.055)
grey   = round(enc(Y))
```

> **Correction (portage Rust)** : cette formule fermée n'est qu'une approximation. Vérifiée exhaustivement sur les 2^24 couleurs contre sharp 0.35.6, elle s'écarte de ±1 sur ~17 % des couleurs et **8 835 couleurs changent de côté du seuil 40** (pic `offering-screen` 0,550 au lieu de 0,519). L'implémentation de référence est celle de `crates/detector/src/screen_state.rs` : tables libvips 8.18 reproduites (calcul `f32`, table d'encodage entière de 257 entrées avec interpolation, arrondi `rint`) — 38 écarts de ±1 sur 2^24 couleurs, aucun ne traverse le seuil ; compte exact de couleurs « claires » vérifié par test (16 435 369). Les mesures d'écart ci-dessous sont celles de la formule fermée.
Vérifié (sortie sharp = formule) : (10,10,10)→10 ; (65,18,12)→34 ; (10,35,14)→30 ; (44,34,8)→35 ; (255,0,0)→127 ; (0,255,0)→220 ; (0,0,255)→76 ; (255,255,255)→255 ; (128,128,128)→128 ; (40,40,40)→40 ; (41,41,41)→41 ; identique avec entrée RGB (3 canaux) ou RGBA (4 canaux). Une LUT 256×3 + `enc` en table suffit. **Écart mesuré** formule ci-dessus vs sortie sharp sur la bande scan complète de `loading-screen-100` (1 451 520 px) : 0 d'écart sur 99,1 %, +1 sur 0,63 % (sharp plus clair), −1 sur 0,21 % ; seulement 12 pixels changent de côté du seuil 40 ; `loading-screen-70` : 29 pixels ; `boot-splash` : 1 pixel (libvips interpole des tables). Sans impact sur les verdicts (marges larges, cf. 4.4). Le commentaire du test screen-state signale qu'une formule de luma « faite main » sous-estimait la valeur sharp et faisait échouer 2 cas.

### 4.4 Valeurs de référence mesurées sur les fixtures (copie fidèle de l'algo exécutée avec sharp 0.35.6 installé en scratchpad ; upstream épingle `^0.34.5` ; non produites par la suite de tests upstream)

`peakRow` indexé dans la bande ; `contrast = peak - avgNearby` ; `plateau = plateauRows/min requis`.

| Fixture | Taille | peak | avgNearby | contrast | plateau | Résultat |
|---|---|---|---|---|---|---|
| loading-screen-100 | 3840×2160 | 0.502 (y=1935) | 0.000 | 0.502 | 32/11 | **true** |
| loading-screen-70 | 3840×2160 | 0.353 (y=2001) | 0.000 | 0.353 | 22/11 | **true** |
| boot-splash | 3840×2160 | 0.223 | 0.090 | 0.133 | 68/11 | false (isolation) |
| boot-autosave-notice | 3840×2160 | 0.234 | 0.000 | 0.234 | 8/11 | false (plateau) |
| boot-epilepsy-warning | 3840×2160 | 0.504 | 0.017 | 0.487 | 6/11 | false (plateau) |
| offering-screen | 3840×2160 | 0.519 | 0.421 | 0.098 | 85/11 | false (isolation) |
| menu-open | 3840×2160 | 0.858 | 0.000 | 0.858 | 1/11 | false (peak > 0.60) |
| lobby-custom / -killer-2 / -one-player / -survivor | 3840×2160 | 1.000 / 0.810 / 0.808 / 1.000 | — | — | — | false (peak > 0.60) |
| lobby-public | 7680×4320 | 1.000 | | | | false (peak > 0.60) |
| gameplay-100 / gameplay-public-2 | 7680×4320 | 1.000 / 0.725 | | | | false (peak > 0.60) |
| endgame-* (5) | 3840×2160 / 7680×4320 | 0.997-1.000 | | | | false (peak > 0.60) |
| map-name-crop-* (2) | 1728×648 | 0.997 / 0.978 | | | | false (peak > 0.60) |

Seuls les 2 `loading-screen-*` doivent sortir `true`.

---

## 5. `ocr-matcher.js` — `OcrMatcher`

### 5.1 API

```
new OcrMatcher({ reverseI18n: Map<string,string>, normalizedI18n: Map<string,string>, realmKeys: Set<string> })
matchLines(lines: string[]) -> { realm: string|null, map: string } | null
// privées : _fuzzyMatchRealmKey(raw), _fuzzyMatchI18n(raw), _classify(englishKey), _tryMatch(candidate)
```
Dépendances : `levenshtein`, `foldName` de `map-match.js` (§11.6). Pur, sans effet de bord.

### 5.2 Construction des tables (`MapDetector._loadI18n`, `map-detector.js:136-190`)

Fichiers : tous les `*.json` de `<racine app>/src/i18n/` (`global.dirname`), 15 fichiers (`de en es es-MX fr it ja ko pl pt-BR ru th tr zh-Hans zh-Hant`), 67 entrées chacun : 66 noms de realms/maps (clés = noms anglais, valeurs = traduction) + `BUTTON_Continue`. Ordre : `fs.readdirSync` puis boucle ; **l'ordre d'insertion des Map JS détermine le résultat des recherches « premier trouvé »** (sous-chaîne, égalité de distance) : préserver l'ordre du JSON (feature `preserve_order` de serde_json / `IndexMap`) et trier les fichiers de façon déterministe (readdirSync Windows = alphabétique ; ordre non garanti ailleurs).

```
for file in files:
  for (englishKey, localizedValue) in entries(json):           // ordre du fichier
     englishKeys.add(englishKey)                                // sert à computeMapNameFolds (realm-catalog)
     if englishKey == 'BUTTON_Continue':
         continueKeywords.add(lower(trim(localizedValue))); continue
     reverseI18n.set(lower(trim(localizedValue)), englishKey)   // écrase si déjà présent
     reverseI18n.set(lower(trim(englishKey)),     englishKey)
     normL = foldName(localizedValue); normE = foldName(englishKey)
     if len(normL) > 2 and not normalizedI18n.has(normL): normalizedI18n.set(normL, englishKey)   // premier gagne
     if len(normE) > 2 and not normalizedI18n.has(normE): normalizedI18n.set(normE, englishKey)
```
Erreurs : dossier illisible → log, retourne (tables vides, `ocrMatcher` reste `null` : crash ultérieur dans `_recognizeMapText`) ; fichier JSON invalide → log et on continue. Puis `_loadRealmKeys()` (§5.5) et `new OcrMatcher(...)`.
Conséquence (mesuré sur les 15 JSON) : pour `ja`, `ko`, `th`, `zh-Hans`, `zh-Hant` (66/66 noms) et `ru` (65/66), `foldName(localisé)` est vide ou ≤ 2 caractères → absent de `normalizedI18n` ; seul `reverseI18n` (exact, minuscule) reconnaît ces noms localisés (et le fuzzy realm/i18n ne s'applique que sur les clés anglaises). Les langues latines (de, en, es, es-MX, fr, it, pl, pt-BR, tr) n'ont aucune valeur ≤ 2.

### 5.3 `_tryMatch(candidate) -> {key, type}|null` (`ocr-matcher.js:49-81`)

```
raw     = lower(trim(candidate))
exact   = reverseI18n.get(raw);              if exact: return {exact, classify(exact)}
normRaw = foldName(raw)
if len(normRaw) > 2:
     k = normalizedI18n.get(normRaw);        if k: return {k, classify(k)}
if len(normRaw) >= 5:
     for (key, value) in normalizedI18n (ordre d'insertion):
         if key.endsWith(normRaw) or key.startsWith(normRaw) or key.includes(normRaw):
             return {value, classify(value)}                       // PREMIER hit, pas le meilleur
if len(raw) >= 4:
     fr = _fuzzyMatchRealmKey(raw)
     if fr:  key = reverseI18n.get(fr) ?? fr;  return {key, classify(key)}
     if len(raw) >= 6:
         fi = _fuzzyMatchI18n( len(normRaw) > 2 ? normRaw : raw )
         if fi: return {fi, classify(fi)}
return null
```
`classify(englishKey) = realmKeys.has(lower(englishKey)) ? 'realm' : 'map'` (ligne 41-43). `realmKeys` est la seule source de vérité realm/map.

`_fuzzyMatchRealmKey(raw)` (`:19-27`) : `MAX_DIST = max(2, floor(JSlen(raw) * 0.18))` ; pour chaque realmKey (ordre d'insertion du Set), `d = levenshtein(raw, realmKey)` ; garde si `d < bestDist` (init `MAX_DIST+1`, comparaison stricte → premier gagne) ; retourne le meilleur si `bestDist <= MAX_DIST`, sinon `null`. Pas de préfiltre de longueur.
`_fuzzyMatchI18n(raw)` (`:29-39`) : même `MAX_DIST` (calculé sur la longueur de l'argument), boucle sur `normalizedI18n` (clé, valeur), **`continue` si `abs(len(key) - len(raw)) > MAX_DIST`**, sinon même sélection ; retourne la **valeur** (clé anglaise).
Seuils (longueurs JS-len) : normalisé exact `> 2` ; sous-chaîne `>= 5` ; flou realm `>= 4` ; flou i18n `>= 6` ; facteur `0.18` ; plancher distance `2`.

### 5.4 `matchLines(lines) -> {realm, map}|null` (`:92-120`)

```
realmCandidate = null; mapCandidate = null
// Passe 1 : chaque ligne seule
for line in lines:
    r = _tryMatch(line); if !r: continue
    if r.type == 'map'   and !mapCandidate:   mapCandidate   = r.key
    if r.type == 'realm' and !realmCandidate: realmCandidate = r.key
if mapCandidate: return { realm: realmCandidate, map: mapCandidate }

// Passe 2 : noms de map coupés sur 2-3 lignes par l'OCR (n'a lieu que s'il n'y a pas de map en passe 1)
for i in 0 .. len(lines)-2:                                   // i < len(lines)-1
    for n in 2 ..= min(3, len(lines) - i):
        chunk = lines[i .. i+n].map(l => lower(trim(l)))
        for joined in [ chunk.join(''), chunk.join(' ') ]:    // d'abord sans séparateur, puis avec espace
            r = _tryMatch(joined)
            if r.type == 'map': return { realm: realmCandidate, map: r.key }
            if r.type == 'realm' and !realmCandidate: realmCandidate = r.key
return null
```
Un realm seul n'est **jamais** retourné (l'écran de chargement affiche toujours une map précise). Une ligne identifiée comme realm ne sert qu'à remplir `realm`. La première map et le premier realm (dans l'ordre des lignes) gagnent. Layout réel : ligne map au-dessus, ligne realm en dessous (cf. fixture `map-name-crop-forgotten-ruins.png`).

Clé finale (SM et Keybind) : `result.realm ? "${realm}/${map}" : map`. `realm` est la clé anglaise issue de `reverseI18n` (casse d'origine, ex. `The MacMillan Estate`) ou, si seul un fuzzy-realm sans entrée i18n, le realmKey en minuscules (ex. `withered isle` dans le test pipeline).

### 5.5 realmKeys (résumé ; autorité = `fallback-realms.js` + `realm-catalog.js`, hors périmètre)

`_loadRealmKeys()` (`map-detector.js:202-240`) : ajoute `FALLBACK_REALMS` (22 entrées lowercase : `autohaven wreckers, backwater swamp, coldwind farm, crotus prenn asylum, dvarka deepwood, forsaken boneyard, gideon meat plant, grave of glenvale, haddonfield, hawkins national laboratory, léry's memorial institute, lery's memorial institute, ormond, raccoon city, red forest, silent hill, sleepless district, springwood, the decimated borgo, the macmillan estate, withered isle, yamaoka estate`), puis parcourt `<userData>/photo/<creator>/<realm>/` : chaque dossier realm (`lowercase`) est ajouté sauf si `!isRealRealmFolder(realm, mapNameFolds)` avec `mapNameFolds = computeMapNameFolds(englishKeys, FALLBACK_REALMS)` (= `foldName(k)` de chaque clé i18n qui n'est pas un realm de FALLBACK). Cumulatif : `reloadRealms()` ne retire jamais rien du Set. **Le `Set` est partagé par référence avec l'`OcrMatcher`** (`this.realmKeys` passé au constructeur, `map-detector.js:185-189`) : `reloadRealms()` (après `PhotoSync`) agit sur le matcher vivant sans le reconstruire — en Rust : état mutable partagé (`Arc<RwLock<IndexSet<String>>>` ou équivalent). Dossier photo absent → fallback seul ; exception → warn + fallback.

---

## 6. `detection-state-machine.js` — `DetectionStateMachine`

### 6.1 Dépendances injectées (`deps`) et valeurs de production (`map-detector.js:303-350`)

| Dep | Type | Prod |
|---|---|---|
| `captureFrame` | `() => Promise<Frame\|null>` | `_captureDBD()` |
| `hasFilledProgressBar` | `(frame) => Promise<bool>` | §4 |
| `isCustomLobby` | `(frame) => Promise<bool>` | `LobbyClassifier.isCustomLobby` (+ `_noteOcrWorking`) |
| `recognizeMapText` | `(frame) => Promise<{realm:string\|null,map:string}\|null>` | §11.5 |
| `detectEndgame` | `(frame) => Promise<{seen,confident,text?}>` | `EndgameDetector.detectEndgame` |
| `onMapDetected` | `(key: string)` | no-op si génération périmée ; sinon IPC `show-map-command` |
| `onMatchEnded` | `(reason: string)` | no-op si génération périmée ; sinon IPC `map-detector-clear` |
| `detectInCustoms` | `() => bool` | `get('detectInCustoms') !== false` |
| `endgameEnabled` | `() => bool` (optionnel) | `get('endgameDetection') === true` ; **absent ⇒ activé** (`_endgameEnabled`, `:213-215`) |
| `idlePollMs` | ms | **1500** (`map-detector.js:335`) |
| `huntPollMs` | ms | **350** (`:336`) — cadence OCR en hunt |
| `huntBarPollMs` | ms | **1000** (`:338`) ; défaut si absent = `huntPollMs` |
| `huntBackoffPollMs` | ms | **1000** (`:341`) ; défaut = `huntPollMs` |
| `huntOcrWindowMs` | ms | **20000** (`:344`) ; défaut = `huntTimeoutMs` |
| `huntTimeoutMs` | ms | **120000** (`:348`) |
| `matchPollMs` | ms | **2500** (`:349`) |
| `barConfirmTicks` | int | non fourni en prod ⇒ défaut **2** (`state-machine:50`) |

Autres constantes en dur : heartbeat log toutes les `2000` ms en HUNTING (`:189`) ; `sleep(idlePollMs)` après exception de tick (`:97`).

### 6.2 État interne (`:5-43`)

`_state ∈ {IDLE, HUNTING, MATCH_ACTIVE}` (init IDLE) ; `_running` ; `_generation` (entier) ; `_lastLobbyWasCustom=false` ; `_matchSeenBright=false` ; `_endgameSeen=false` ; `_detectorOwnsOverlay=false` ; `_barSightings=0` ; `_lastHuntFailed=false` ; `_skipMatchActive` (non initialisé = falsy, posé dans `_runHunting`).

### 6.3 Cycle de vie, génération, annulation

```
start():  if running: return; running = true; gen = ++generation; spawn _run(gen)   // si _run lève: log, et si gen == generation: running = false
stop():   running = false; generation++; state = IDLE; barSightings = 0
live(g):  running && generation == g
_run(g):  while live(g):
              try { match state: IDLE→_tickIdle(g); HUNTING→_runHunting(g); MATCH_ACTIVE→_runMatchActive(g) }
              catch e: if !live(g): break;  log; sleep(idlePollMs)        // un tick raté ne tue pas la boucle
releaseOverlay(): detectorOwnsOverlay = false     // appelé quand l'utilisateur pose/cache une map à la main
_confirmBar(): barSightings++; if barSightings < (barConfirmTicks ?? 2): return false; barSightings = 0; return true
```
**Annulation** : aucun abort d'OCR en vol. Chaque `await` d'une dep est suivi de `if (!live(g)) return;` : une lecture qui se termine après `stop()` (ou après `stop()+start()`) ne déclenche aucun callback ni ne modifie l'état. En plus, `MapDetector` entoure `onMapDetected/onMatchEnded` d'un test `generation === this._generation` de l'orchestrateur (§11). Port Rust : `generation: AtomicU64` + vérification après chaque `.await` (ou `CancellationToken` + vérif de génération), une seule boucle active.

### 6.4 Pseudo-code par état

**IDLE — `_tickIdle(g)`** (`:102-127`) :
```
frame = await captureFrame()
if frame and live(g):
    if await hasFilledProgressBar(frame):
        if !live(g): return
        if _confirmBar():                         // 2 sightings consécutifs (barSightings)
            state = HUNTING; return               // SANS sleep
        await sleep(idlePollMs); return           // => 2 sightings espacées de ≥ idlePollMs (1,5 s)
    barSightings = 0                              // tout tick sans barre remet à 0 (une frame null NE remet PAS à 0)
    if detectInCustoms():  lastLobbyWasCustom = false
    else:  custom = await isCustomLobby(frame);  if live(g): lastLobbyWasCustom = custom   // OCR roster à chaque tick IDLE sans barre
await sleep(idlePollMs)
```

**HUNTING — `_runHunting(g)`** (`:129-203`) :
```
if lastLobbyWasCustom and !detectInCustoms():
    state = MATCH_ACTIVE; skipMatchActive = true; return          // pas d'OCR map, suivi de fin seulement (6.4)
skipMatchActive = false

startedAt = now; deadline = startedAt + huntTimeoutMs
ocrWindowMs = huntOcrWindowMs ?? huntTimeoutMs
barPollMs   = huntBarPollMs ?? huntPollMs
ocrPollMs   = lastHuntFailed ? (huntBackoffPollMs ?? huntPollMs) : huntPollMs
lastBarAt = startedAt; ocrReads = 0; pendingKey = null; lastHeartbeatAt = startedAt

while live(g) and state == HUNTING and now < min(deadline, lastBarAt + ocrWindowMs):
    pollMs = ocrPollMs
    frame = await captureFrame()
    if frame and live(g):
        loading = await hasFilledProgressBar(frame);  if !live(g): return
        if loading:
            lastBarAt = now; pendingKey = null; pollMs = barPollMs          // barre visible : pas d'OCR, fenêtre OCR repoussée
        else:
            ocrReads++
            result = await recognizeMapText(frame);  if !live(g): return
            if result:
                key = result.realm ? "realm/map" : map
                if key == pendingKey:                                        // 2e lecture identique -> confirmé
                    onMapDetected(key)
                    detectorOwnsOverlay = true; matchSeenBright = false; endgameSeen = false; lastHuntFailed = false
                    state = MATCH_ACTIVE; return
                pendingKey = key                                              // candidat
            // result == null : pendingKey N'EST PAS remis à nul (A, null, A confirme)
    if now - lastHeartbeatAt >= 2000: log heartbeat; lastHeartbeatAt = now
    await sleep(pollMs)

// sortie de boucle (timeout ou fenêtre OCR écoulée)
if live(g) and state == HUNTING:
    lastHuntFailed = true; matchSeenBright = false; endgameSeen = false
    state = MATCH_ACTIVE                                  // "MATCH_ACTIVE anyway": on continue à surveiller la fin du match
```
Notes : la condition de boucle est évaluée avant chaque itération (pas de test du deadline entre capture et OCR) ; frame `null` ⇒ pas d'OCR, dort `ocrPollMs` ; `detectorOwnsOverlay` n'est **pas** modifié sur échec (une ancienne map détectée peut rester « possédée »). `key` compare la chaîne complète : realm `null` vs realm présent = clés différentes.

**MATCH_ACTIVE — `_runMatchActive(g)`** (`:217-281`) :
```
if skipMatchActive:                                       // custom + detectInCustoms=false
    await _tickIdle(g)                                    // mêmes captures/seuil barre/classification lobby qu'en IDLE
    if state == HUNTING:                                  // _tickIdle a vu 2 barres et passé en HUNTING
        state = IDLE                                      // on ré-évalue le flag custom au prochain lobby
        await sleep(matchPollMs)                          // sinon spin (le chemin "barre" de _tickIdle ne dort pas)
    return

endgameEnabled = _endgameEnabled()
frame = await captureFrame()
if frame and live(g):
    endgame = endgameEnabled ? await detectEndgame(frame) : {seen:false};  if !live(g): return
    if endgame.seen:
        if endgame.confident or endgameSeen:
            how = endgame.confident ? "confident read" : "confirmed on 2 consecutive reads"
            _endMatch("end screen " + how + ": " + (endgame.text || '?'))
            state = IDLE; return
        endgameSeen = true                                // candidat bas-confiance
        await sleep(matchPollMs); return
    endgameSeen = false

    loadingScreen = await hasFilledProgressBar(frame);  if !live(g): return
    if loadingScreen:
        if matchSeenBright and _confirmBar():             // 2 sightings consécutifs ET du vrai gameplay déjà vu
            if endgameEnabled: _endMatch("loading bar seen during the match (missed end screen)")
            // sinon (endgame off) : log seulement, la map reste affichée
            state = HUNTING; return
        // (si !matchSeenBright : rien, barSightings non incrémenté)
    else:
        matchSeenBright = true; barSightings = 0          // gameplay réel vu => une barre future = nouveau chargement
await sleep(matchPollMs)

_endMatch(reason): if detectorOwnsOverlay: onMatchEnded(reason);  detectorOwnsOverlay = false
```
`_matchSeenBright` empêche le chemin « barre » de se déclencher sur la queue de l'écran de chargement dont on vient (remis à `false` à la confirmation et au timeout de hunt).

### 6.5 Table des transitions

| De | Événement / garde | Vers | Actions |
|---|---|---|---|
| IDLE | barre vue, `_confirmBar()` vrai (2 ticks de suite) | HUNTING | — |
| IDLE | barre vue, streak incomplet | IDLE | dort `idlePollMs` |
| IDLE | pas de barre | IDLE | `barSightings=0` ; si `!detectInCustoms()` classe le lobby |
| HUNTING | `lastLobbyWasCustom && !detectInCustoms()` | MATCH_ACTIVE (skip) | `skipMatchActive=true` |
| HUNTING | 2 lectures identiques | MATCH_ACTIVE | `onMapDetected`, `detectorOwnsOverlay=true`, `matchSeenBright=false`, `endgameSeen=false`, `lastHuntFailed=false` |
| HUNTING | `now ≥ min(startedAt+huntTimeoutMs, lastBarAt+huntOcrWindowMs)` | MATCH_ACTIVE | `lastHuntFailed=true`, `matchSeenBright=false`, `endgameSeen=false` |
| MATCH_ACTIVE | endgame vu, confiant ou 2e lecture consécutive | IDLE | `_endMatch(...)` |
| MATCH_ACTIVE | barre (2 de suite) et `matchSeenBright` | HUNTING | `_endMatch(...)` seulement si `endgameEnabled` |
| MATCH_ACTIVE(skip) | `_tickIdle` passe en HUNTING | IDLE | dort `matchPollMs` |
| tout | `stop()` | IDLE | génération++ |

### 6.6 Fréquences effectives

IDLE : tick = capture + barre (+ OCR roster si `!detectInCustoms`) + 1500 ms. HUNTING : 350 ms entre lectures OCR (1000 ms en backoff après un hunt raté ; 1000 ms pendant que la barre est visible ; l'OCR ne tourne que `huntOcrWindowMs`=20 s après la dernière barre vue ; cap total 120 s). MATCH_ACTIVE : 2500 ms.

---

## 7. `endgame-detector.js` — `EndgameDetector`

```
new EndgameDetector(ocr: OcrService, continueKeywords: string[])
detectEndgame(frame) -> Promise<{ seen: bool, confident: bool, text: string }>
exports: EndgameDetector, ROI, ROI_X_START_FRAC=0.75, ROI_Y_START_FRAC=0.90, CONFIDENT_MIN=0.85
```
- `CONFIDENT_MIN = 0.85` (`endgame-detector.js:20`) ; confiance PaddleOCR 0-1 (réelle : 0.97-1.00 sur toutes les fixtures endgame ; ex-échelle tesseract 0-100).
- Constructeur : mots-clés = `continueKeywords` si non vide sinon `['continue']`, `lower(trim())` ; `keywordTargets = Set( stripNonLetters(k) ).filter(non vide)`. En prod `continueKeywords` = les 15 valeurs `BUTTON_Continue` : `FORTFAHREN, CONTINUE, CONTINUAR (es/es-MX/pt-BR), CONTINUER, CONTINUA, 続ける, 계속, KONTYNUUJ, ПРОДОЛЖИТЬ, ดำเนินการต่อ, DEVAM ET, 继续, 繼續` (minuscule/trim ; dédupliquées par Set), **figées à la création de la SM**, indépendantes de `ocrLanguage`.
- `stripNonLetters(s) = lower(s).replace(/[^\p{L}]/gu, '')` (ne garde que les lettres Unicode `\p{L}` ; chiffres, ponctuation, espaces supprimés ; les marques `\p{M}` aussi, p. ex. voyelles thaï — appliqué des deux côtés donc cohérent).

```
fn detectEndgame(frame):
    items = (await ocr.recognize(frame, {roi: ENDGAME_ROI})).items           // [{text, confidence, box}]
    matches = items.filter(i => keywordTargets.has(stripNonLetters(i.text || '')))   // égalité de TOKEN ENTIER, pas sous-chaîne
    return { seen: matches.len > 0,
             confident: matches.any(i => i.confidence >= 0.85),
             text: matches.map(i => '"' + i.text + '" (' + toFixed(i.confidence, 2) + ')').join(', ') }
```
`"continue|"` (glyphe collé) matche ; `"continued"` non (lettres en plus). Effet de bord : un appel OCR (inférence worker) ; en `DEBUG`, écrit un crop.
Usage SM : voir §6.4 (confiant = 1 lecture suffit ; sinon 2 lectures consécutives `seen`).

---

## 8. `lobby-classifier.js` — `LobbyClassifier`

```
new LobbyClassifier(ocr)
isCustomLobby(frame) -> Promise<bool>
looksLikePlayerName(item{text, confidence}) -> bool          // exporté (testable)
```
Constantes (`lobby-classifier.js`) : `MIN_LINE_LETTERS = 6` (:30), `MAX_LINE_WORDS = 4` (:31), `MIN_CONFIDENCE = 0.9` (:32), `CUSTOM_LOBBY_MIN_LINES = 2` (:38), ROI §3.1.

```
fn looksLikePlayerName(item):
    text = trim(item.text || '')
    letters = count(\p{L} in text)
    if letters < 6: return false                       // « You », monnaie « 165 454 » (0 lettre)
    if (item.confidence ?? 0) < 0.9: return false
    words = split(text, /\s+/).filter(non vide)
    if len(words) > 4: return false                    // phrases de toast replay
    return text != toUpperCase(text)                   // rejette les libellés HUD en MAJUSCULES (DISTRACTION, ASSIST, BOLD)

fn isCustomLobby(frame):
    items = (await ocr.recognize(frame, {roi: LOBBY_ROI})).items
    return count(items.filter(looksLikePlayerName)) >= 2
```
Justifications : un custom ne démarre pas sans tueur + ≥ 1 survivant → le roster a toujours ≥ 2 lignes de noms avant le chargement (hôte + 1 bot = exactement 2) ; les écrans publics (lobby, menus, boot, endgame) en mesurent 0-1. PaddleOCR lit les libellés HUD/perks dans ce même coin bien plus volontiers que tesseract → filtrage par forme. **Piège** : `text !== text.toUpperCase()` est `false` pour tout texte sans casse (CJK, thaï) ⇒ les noms de joueurs non cased ne comptent jamais comme roster ; `toUpperCase` JS applique les règles Unicode complètes (`ß`→`SS`) — utiliser `to_uppercase()` Rust (équivalent) et `\p{L}` (pas `char::is_alphabetic`).
Utilisé seulement quand `detectInCustoms() == false` (§6.4 IDLE).

---

## 9. `keybind-detector.js` — `KeybindDetector`

```
new KeybindDetector(deps)   // deps: captureFrame, recognizeMapText, onMapDetected(key), onStatus({state,reason?,key?,reads?}), onError?(err), pollMs, burstMs
start()      // idempotent ; running=true ; generation++ (seulement si non déjà running)
stop()       // running=false ; generation++ ; burst = null
trigger()    // appui hotkey
get scanning -> bool   // burst en cours
```
Valeurs prod (`map-detector.js:377-378`) : `pollMs = 400`, `burstMs = 8000`.

```
fn trigger():
    if !running: log "ignored"; return
    deadline = now + burstMs                       // CHAQUE appui réarme à now+burstMs (pas d'addition)
    if burst != null: log "burst extended"; return // pas de 2e boucle
    g = generation
    burst = _runBurst(g).catch(log "burst crashed").finally(|| if generation == g: burst = null)

fn _runBurst(g):
    startedAt = now; reads = 0; sawWindow = false
    onStatus({state:'scanning'})
    while live(g) and now < deadline:             // live = running && generation == g
        try:
            frame = await captureFrame();  if !live(g): return
            if !frame: break                       // pas de fenêtre DBD : inutile de réessayer 8 s
            sawWindow = true; reads++
            result = await recognizeMapText(frame);  if !live(g): return
            if result:
                key = result.realm ? "realm/map" : map
                onMapDetected(key); onStatus({state:'matched', key, reads}); return     // 1re lecture gagnante, pas de double confirmation
        catch err:
            if !live(g): return
            log; onError?(err)                     // la rafale continue
        await sleep(pollMs)                        // après chaque itération (lecture vide, exception)
    if !live(g): return
    reason = sawWindow ? 'no map title seen' : 'Dead by Daylight window not found'
    onStatus({state:'not-found', reason, reads})
```
Notes : la deadline n'est testée qu'en tête de boucle (dépassement possible d'une lecture) ; `onMapDetected` précède `onStatus('matched')` ; fenêtre perdue en cours de rafale après `sawWindow` ⇒ raison `no map title seen`. Sur `onError`, l'orchestrateur envoie `_sendModelError(err)`. Pas de logique lobby/endgame/`detectInCustoms` ; pas de tick de fond ; les sessions ONNX sont préchauffées par `startAutomatic` (`ocr.prepare`).
Orchestrateur : `triggerKeybindDetection()` (`map-detector.js:384-398`) : sans `_keybindDetector` → log ; si de plus pas de `_stateMachine` (détection off) → IPC `map-detector-keybind-status {state:'not-found', reason:'Auto-detect is off, turn on the switch in the top bar'}` ; avec state machine (mode automatic) → ignoré (log seulement) ; sinon `trigger()`.

---

## 10. Hotkey `detect-map`

`hotkeyDetectMap` défaut `F8` (justification : DBD ne lie aucune touche F ; Ctrl/Shift+touche se déclencherait en s'accroupissant/sprintant). Enregistré par `hotkeys.js` **uniquement** si `detectionMode === 'keybind'` (`activeSystemHotkeys`), rechargé au changement de `detectionMode` : un raccourci global « avale » la touche pour le jeu et masquerait un hotkey de map personnalisé. Action traitée en main : `win.mapDetector.triggerKeybindDetection()`.

---

## 11. `map-detector.js` — orchestrateur `MapDetector`

### 11.1 API

```
new MapDetector(mainWindow, settings)         // charge i18n + realms, enregistre l'IPC, construit OcrService
startAutomatic(): Promise<void>               // idempotent
stopAutomatic():  Promise<void>
triggerKeybindDetection(): void
reloadRealms(): void
stop(): Promise<void>                         // = stateMachine?.releaseOverlay() ; NE arrête PAS la détection (nom trompeur)
```
Dépendances : `electron` (`ipcMain`, `app.getPath('userData')`), `node-screenshots`, tous les modules §4-9, `OcrService`, `ERROR_CODES` (ocr-service), `foldName`, `global.dirname`.

### 11.2 Génération côté orchestrateur

`_generation` incrémenté par `stopAutomatic()`. `_ensureStateMachine` / `_ensureKeybindDetector` capturent la génération à leur création ; leurs callbacks (`onMapDetected`, `onMatchEnded`, `onStatus`, `onError`) sont no-op si `generation !== this._generation`. `startAutomatic` capture aussi la génération pour la promesse `ocr.prepare` (statut `ready`/`error` ignoré si périmé).

### 11.3 `startAutomatic()` (`:404-425`)

```
generation = _generation
if _mode() == 'keybind': _ensureKeybindDetector().start()
else: sm = await _ensureStateMachine(); sm.start()        // _ensureStateMachine ne crée qu'une fois (retourne l'existante)
ocr.prepare(_language())                                   // en parallèle de la boucle : 1er run = téléchargement des modèles
    .then(|| if generation == _generation: send('map-detector-model-status', {state:'ready', message:'OCR models ready.'}))
    .catch(err => if generation == _generation: log; _sendModelError(err))
```
Rappelé à chaud : renvoie un `ready` de plus. Les créations de `EndgameDetector(ocr, [...continueKeywords])` et `LobbyClassifier(ocr)` se font dans `_ensureStateMachine`.

### 11.4 `stopAutomatic()` (`:433-443`)

```
_generation++
stateMachine?.stop(); stateMachine = null
keybindDetector?.stop(); keybindDetector = null
endgameDetector = null; lobbyClassifier = null; _dbdWindow = null
await ocr.dispose()     // libère les sessions ONNX ; n'attend ni inférence en vol ni téléchargement
```
Les sessions OCR restent chargées entre les matchs et lors des changements de map manuels (recréer à chaque chargement coûtait plus cher) ; libérées seulement ici (switch off / changement de langue / changement de mode via stop+start renderer).

### 11.5 `_recognizeMapText(frame)` (`:505-516`)

```
(DEBUG: sauver le crop MAP_NAME_ROI)
{items} = await ocr.recognize(frame, {roi: MAP_NAME_ROI});  _noteOcrWorking()
lines = items.map(i => trim(i.text)).filter(t => JSlen(t) > 3)       // ≥ 4 caractères, ordre du moteur OCR
log "OCR in N ms, lines: l1 | l2 …" (ou <none>)
if lines.empty: return null
return ocrMatcher.matchLines(lines)
```

### 11.6 Interfaces hors périmètre appelées

- `OcrService.recognize(frame, {language?, roi?: {x,y,width?,height?}}) -> Promise<{items: [{text:string, confidence:number 0-1, box}], text:string}>` ; `frame` = Buffer encodé **ou** `{data,width,height,channels}` ; applique `cropRect(roi)` puis RGB ; langue = callback `language()` (réglage `ocrLanguage`) ; `'all'` essaie les groupes de script dans l'ordre et prend le premier non vide. `prepare(language?)`, `dispose()`. Constructeur : `{modelsDir: env OCR_MODELS_DIR || <userData>/ocr-models, language: () => string, onDownloadProgress({modelId, receivedBytes, totalBytes})}`. `items` = lignes aplaties (`parsed.lines.flat()`).
- `map-match.js` : `foldName(s)` (`map-match.js:48-57`) :
  ```js
  String(s || '')
      .normalize('NFD')
      .replace(/[̀-ͯ]/g, '')        // retire les diacritiques combinants
      .toLowerCase()
      .replace(/['`´’]/g, '')       // retire U+0027, U+0060, U+00B4, U+2019 (U+0027 figure deux fois dans la source)
      .replace(/[^a-z0-9]+/g, ' ')            // tout le reste -> espace
      .replace(/\s+/g, ' ')
      .trim()
  ```
  **Tout caractère hors `[a-z0-9]` (cyrillique, CJK, thaï…) devient un espace** ⇒ chaîne vide ou quasi vide pour ces langues. `levenshtein(a,b)` : distance d'édition classique (coût 1 insertion/suppression/substitution) sur unités de code UTF-16 (`map-match.js:90-106`).
- `findClosestMapMatch(key)` : côté renderer, hors détecteur.

---

## 12. `scripts/detector-test.js` (bout-en-bout, sous Electron, `npm run detector-test`)

- `global.dirname = <repo>` ; `app.setName(package.json.name)` (`dbd-map`) avant tout chemin (sinon les modèles sont re-téléchargés dans `~/.config/Electron`) ; switch `no-sandbox`.
- Settings fake : `{ocrLanguage:'eng', detectInCustoms:true, mapDetection:true, endgameDetection:true}` (`get(k)` renvoie `values[k] ?? null`). `mainWindow.send` enregistre `[event, ...data]`.
- `detector._captureDBD` remplacé par une séquence de frames (index = nombre de captures, clampé au dernier) : `[loading, loading, loading, intro, intro, intro, endgame, endgame]` où `loading` = `loading-screen-100.png` en RGBA brut, `endgame` = `endgame-public-scoreboard.png` en Buffer PNG (exerce les deux formes), `intro` fabriquée par `mapIntroFrame()` :
  - base `loading-screen-100.png` (3840×2160) ; source `map-name-crop-forgotten-ruins.png` (1728×648).
  - bande source : `left=round(sw*0.04)`, `top=round(sh*0.50)`, `width=round(sw*0.65)`, `height=round(sh*0.24)`.
  - cible dans la base : `left=round(W*0.03)`, `top=round(H*0.665)`, `width=round(W*0.45)`, `height=round(H*0.065)` ; la bande est redimensionnée `fit:'fill'` à la cible et collée.
  - le quart bas est noirci : rectangle noir de `(0, floor(H*0.75))` à `(W, H)` (la barre disparaît ; le hunt n'OCR jamais tant que la barre est visible).
- Déroulé : `startAutomatic()`, `ocr.prepare('eng')`, boucle ≤ 60 s (pas 200 ms) surveillant `detector._stateMachine.state`, premier `show-map-command`, premier `map-detector-clear`.
- Succès (`exit 0`) si : `detected === 'Forgotten Ruins'` (clé = map seule : la ligne realm n'est pas dans la frame synthétisée), `cleared === true`, et `map-detector-model-status` a émis au moins un `state:'ready'`. Sinon `FAILED`, exit 1.

---

## 13. Fixtures `test/fixtures/map-detector/*.png` (21 fichiers)

Dimensions lues dans l'en-tête IHDR ; colortype PNG 2 = RGB, 6 = RGBA ; profondeur 8 bits. Toutes sont des captures de client **anglais**.

| Fichier | Dim. | Type | Octets | Contenu | Utilisé par |
|---|---|---|---|---|---|
| boot-autosave-notice | 3840×2160 | RGB | 745 647 | écran de démarrage DBD, avis de sauvegarde (1 ligne de texte centrée dans la bande scan) | screen-state (faux positif barre) |
| boot-epilepsy-warning | 3840×2160 | RGB | 1 116 271 | avertissement épilepsie (idem) | screen-state |
| boot-splash | 3840×2160 | RGB | 212 241 | splash de boot (ligne large non isolée) | screen-state |
| endgame-custom-scoreboard | 3840×2160 | RGB | 5 850 896 | scoreboard fin de custom (sans préfixe « MATCH », autre position/échelle) | endgame (attendu CONTINUE confiant), lobby-classifier (≠ custom) |
| endgame-public-bloodpoints | 3840×2160 | RGB | 5 266 065 | écran bloodpoints post-match | endgame |
| endgame-public-grade | 3840×2160 | RGB | 5 207 134 | écran grade | endgame |
| endgame-public-level | 7680×4320 | RGBA | 7 792 972 | écran niveau | endgame |
| endgame-public-scoreboard | 7680×4320 | RGBA | 9 356 544 | scoreboard public (affiche « You » + ligne monnaie) | endgame, lobby-classifier, screen-state, `ocr-service.test.js`, detector-test |
| gameplay-100 | 7680×4320 | RGBA | 8 337 083 | gameplay UI 100 % (libellés HUD, toast replay) | endgame, lobby, screen-state |
| gameplay-public-2 | 7680×4320 | RGBA | 9 533 939 | gameplay public (HUD « DISTRACTION », « ASSIST », toast replay) | endgame, lobby, screen-state |
| loading-screen-100 | 3840×2160 | RGB | 231 841 | écran de chargement, UI Scale 100 %, **barre pleine, sans titre de map** | screen-state (true), endgame, detector-test |
| loading-screen-70 | 3840×2160 | RGB | 248 555 | chargement UI Scale 70 % (barre à une autre position y) | screen-state (true), endgame, ocr-pipeline (OCR full-frame, attendu null) |
| lobby-custom | 3840×2160 | RGB | 6 780 371 | lobby custom, roster visible haut-droite | lobby (true), endgame (≠), screen-state (false) |
| lobby-custom-killer-2 | 3840×2160 | RGBA | 14 277 357 | custom vue tueur, roster bas (~0.39 de H) | lobby (true) — régression ROI 0.32 |
| lobby-custom-one-player | 3840×2160 | RGBA | 14 236 662 | custom minimal (hôte + 1 bot = 2 lignes) | lobby (true) — régression seuil |
| lobby-custom-survivor | 3840×2160 | RGBA | 13 424 237 | custom vue survivant, roster bas | lobby (true) |
| lobby-public | 7680×4320 | RGBA | 10 416 691 | lobby public (pas de roster) | lobby (false), endgame (≠), screen-state (false) |
| map-name-crop-forgotten-ruins | 1728×648 | RGB | 1 965 562 | **crop déjà découpé** (≈ 45 % × 30 % d'un 4K) : « FORGOTTEN RUINS » (ligne 1) / « THE DECIMATED BORGO » (ligne 2), fond marais brumeux | ocr-pipeline, detector-test (source) |
| map-name-crop-freddy-fazbears-pizza | 1728×648 | RGBA | 3 025 750 | crop : « Freddy Fazbear's Pizza » / « Withered Isle », fond herbe/feuillage dense | ocr-pipeline |
| menu-open | 3840×2160 | RGB | 2 111 482 | menu en match (« TAB » / « MATCH DETAILS ») | endgame, lobby, screen-state |
| offering-screen | 3840×2160 | RGB | 2 143 838 | écran d'offrandes | endgame, screen-state |

**Provenance de la colonne « Contenu »** : seule `map-name-crop-forgotten-ruins` a été visualisée ; les autres descriptions sont déduites des noms de fichiers et des commentaires de tests. Les dimensions, types PNG et tailles sont lus dans les fichiers.

Les 2 `map-name-crop-*` sont passés à `ocr.recognize(buf)` **sans ROI** (déjà recadrés). `ocr.recognize` des autres fixtures se fait avec le ROI de chaque détecteur.

---

## 14. Cas de test à reproduire (`test/map-detector/*.test.js`, runner `node --test`)

Légende : « OCR réel » = nécessite les modèles PaddleOCR (`eng`) ; skip sinon (`helpers/ocr.js`, `OCR_MODELS_DIR`). Tous : fixtures en langue `eng`.

### 14.1 `screen-state.test.js` (10 tests, 100 % pixels, pas d'OCR)

Helpers : `syntheticFrame({W=1920,H=1080,background,barWidthFrac|null,barYFrac=0.9,barHeightFrac=0.01})` = PNG RGB fond uni + rectangle blanc, largeur `round(0.7·W·barWidthFrac)` centrée dans la zone scan, `y=round(H·barYFrac)`, hauteur `max(2, round(H·barHeightFrac))` ; `spikeFrame({baseFrac=0.35, taperRows=6})` = fond (8,8,8), triangle blanc de base `round(0.7·W·0.35)` centré, base à `y=round(0.9H)`, sommet 6 lignes plus haut.

| # | Entrée | Attendu |
|---|---|---|
| 1 | `loading-screen-100.png` | `true` |
| 2 | `loading-screen-70.png` | `true` |
| 3 | `boot-splash.png` | `false` |
| 4 | `menu-open, lobby-public, lobby-custom, gameplay-100, gameplay-public-2, endgame-public-scoreboard, offering-screen` | tous `false` |
| 5 | `boot-autosave-notice`, `boot-epilepsy-warning` | `false` (cause : plateau) |
| 6 | synthétique, barre 0.4 de la zone, fonds (10,10,10), (65,18,12), (10,35,14), (44,34,8) | `true` pour chaque fond |
| 7 | fond (10,10,10), barre largeur 1.0 | `false` (peak 1.0 > 0.6) |
| 8 | fond (10,10,10), barre 0.4, `barYFrac=0.75`, `barHeightFrac=0.25` (toute la bande) | `false` (pas d'isolation) |
| 9 | `spikeFrame()` (pic triangulaire 6 lignes) | `false` (plateau trop étroit) |
| 10 | Pour chaque PNG du dossier : version raw RGBA (`ensureAlpha().raw()`, `channels` de sharp) vs PNG | résultats **identiques** |

### 14.2 `detection-state-machine.test.js` (28 tests, deps simulées)

Monde fake : écran ∈ `lobby|gameplay|loading|intro|end` ; `hasFilledProgressBar = frame==='loading'` ; `recognizeMapText = frame==='intro' ? {realm:null,map:'Blood Lodge'} : null` ; `detectEndgame = frame==='end' ? {seen:true,confident:true,text:'"CONTINUE" (0.99)'} : {seen:false,confident:false}` ; `isCustomLobby=false` ; `detectInCustoms=true`. Défauts de test : `idlePollMs=5, huntPollMs=5, huntTimeoutMs=5000, huntOcrWindowMs=40, matchPollMs=5` (pas de `huntBarPollMs`/`huntBackoffPollMs`/`barConfirmTicks`/`endgameEnabled` ⇒ défauts SM : endgame activé). `playIntro` : écran `loading` → attend HUNTING ; `intro` → attend MATCH_ACTIVE ; `gameplay`, +30 ms.

| # | Scénario | Attendu |
|---|---|---|
| 1 | écran `lobby`, 50 ms | reste IDLE |
| 2 | loading → intro | HUNTING puis MATCH_ACTIVE ; `onMapDetected == ['Blood Lodge']` ; ≥ 2 appels `recognize` |
| 3 | `hasFilledProgressBar` vrai une seule fois (`++n===1`) | reste IDLE ; `recognize == 0` |
| 4 | `barConfirmTicks=3`, sightings aux appels 1,2,4,5 | reste IDLE (jamais 3 de suite) |
| 5 | `huntOcrWindowMs=5000`, écran `loading` maintenu 60 ms | reste HUNTING ; `recognize == 0` |
| 6 | lectures successives `{null,'Wrong Map'}`, `{Autohaven Wreckers, Blood Lodge}` ×2 | `onMapDetected == ['Autohaven Wreckers/Blood Lodge']` (la mauvaise lecture ne déclenche rien) |
| 7 | `huntTimeoutMs=10000`, `huntOcrWindowMs=30`, loading puis gameplay | MATCH_ACTIVE en < 300 ms ; aucune map détectée |
| 8 | `huntOcrWindowMs=60`, barre qui clignote (4× : gameplay 30 ms / loading 15 ms) | reste HUNTING (la barre rouvre la fenêtre) |
| 9 | `huntTimeoutMs=40`, `huntOcrWindowMs=5000`, barre maintenue | MATCH_ACTIVE en < 300 ms ; `recognize == 0` |
| 10 | `huntPollMs=2, huntBackoffPollMs=200, huntOcrWindowMs=60` : hunt1 sans titre puis 2e hunt via barre en MATCH_ACTIVE (après 20 ms de gameplay) | hunt1 : ≥ 3 lectures en 30 ms ; hunt2 : ≤ 1 lecture en 30 ms (backoff) |
| 11 | `detectEndgame → {seen: frame==='end', confident:false}` ; après playIntro écran `end` | retour IDLE ; `onMatchEnded.length == 1` (2 lectures bas-confiance consécutives) |
| 12 | endgame confiant, compteur de lectures | IDLE ; `onMatchEnded == 1` ; **1 seule** lecture endgame |
| 13 | une seule lecture `seen` bas-confiance puis plus rien (60 ms) | reste MATCH_ACTIVE ; `onMatchEnded == []` |
| 14 | script `[true,false,true,true]` bas-confiance | IDLE ; `onMatchEnded == 1` |
| 15 | MATCH_ACTIVE, `detectEndgame` jamais vu, écran `loading` | → HUNTING ; `onMatchEnded.length == 1` |
| 16 | une seule barre (flash) en MATCH_ACTIVE | reste MATCH_ACTIVE ; pas de nouvelle lecture OCR |
| 17 | `captureFrame` lève à la 1re invocation | boucle survit : MATCH_ACTIVE atteint, `_running == true` |
| 18 | `huntOcrWindowMs=20` : loading → gameplay (hunt vide) → `end` | MATCH_ACTIVE puis IDLE ; `onMapDetected == []` ; `onMatchEnded == []` |
| 19 | idem puis, 20 ms de gameplay, écran `loading` | → HUNTING ; `onMatchEnded == []` |
| 20 | map confirmée puis `releaseOverlay()` puis écran `end` | IDLE ; `onMatchEnded == []` |
| 21 | `isCustomLobby=true`, `detectInCustoms=false` : lobby 20 ms → loading 30 → intro 30 → end 30 | `recognize == 0` ; rien détecté ; `onMatchEnded == []` |
| 22 | `detectInCustoms=true`, 60 ms en IDLE | `isCustomLobby` jamais appelé (0) |
| 23 | `detectInCustoms=false`, 60 ms en IDLE | `isCustomLobby` appelé (> 0) |
| 24 | 2e lecture OCR bloquée ; `stop()` ; `recognizeMapText = null` ; `start()` ; libération | `onMapDetected == []` (boucle périmée muette) |
| 25 | `captureFrame` 5 ms, `idlePollMs=20` ; `stop()+start()` ; 200 ms | ≤ 10 captures (une seule boucle) |
| 26 | `endgameEnabled=false`, `detectEndgame` confiant, écran `end` 40 ms | reste MATCH_ACTIVE ; 0 appel `detectEndgame` ; `onMatchEnded == 0` ; map conservée |
| 27 | `endgameEnabled=false`, écran `loading` en MATCH_ACTIVE | → HUNTING ; `onMatchEnded == 0` |
| 28 | `endgameEnabled=true`, écran `end` | `onMatchEnded[0]` matche `/end screen confident read: "CONTINUE" \(0\.99\)/` |

### 14.3 `keybind-detector.test.js` (8 tests)

Fake : écran `gameplay` ; `recognize` renvoie `{realm:'MacMillan Estate',map:'Coal Tower'}` si `intro` ; `pollMs=5`, `burstMs=60`.

| # | Scénario | Attendu |
|---|---|---|
| 1 | `start()` sans `trigger()` 30 ms | 0 lecture |
| 2 | `burstMs=1000`, trigger, ≥ 2 lectures, écran → `intro` | `onMapDetected == ['MacMillan Estate/Coal Tower']` ; statuts `['scanning','matched']` ; plus de lecture après match ; `scanning == false` |
| 3 | trigger sans titre | statut `not-found` ; aucune détection ; `scanning == false` ; plus de lecture après |
| 4 | `burstMs=50`, trigger, +35 ms, 2e trigger ; lecture 1 ms | `not-found` ; durée totale ≥ 80 ms ; `maxInFlight == 1` ; un seul `scanning` |
| 5 | lecture bloquée, `stop()`, libération | `onMapDetected == []` ; statuts `['scanning']` |
| 6 | `trigger()` sans `start()` | ignoré (0 lecture) |
| 7 | `captureFrame → null` | `not-found` ; 0 lecture ; `scanning == false` |
| 8 | 1re lecture lève (`worker hiccup`), 2e OK ; `burstMs=1000` | 1 détection ; `onError` reçoit `['worker hiccup']` |

### 14.4 `ocr-matcher.test.js` (8 tests, sans OCR)

Table synthétique : `reverseI18n`/`normalizedI18n` = `{blood lodge→Blood Lodge, autohaven wreckers→Autohaven Wreckers, the macmillan estate→The MacMillan Estate, coal tower→Coal Tower}`, `realmKeys = {autohaven wreckers, the macmillan estate}`.

| # | Entrée `lines` | Attendu |
|---|---|---|
| 1 | `['Blood Lodge','Autohaven Wreckers']` | `{realm:'Autohaven Wreckers', map:'Blood Lodge'}` |
| 2 | `['Autohaven Wreckers','Blood Lodge']` | idem (régression ordre realm/map) |
| 3 | `['Autohaven Wreckers','garbled unreadable ocr junk']` | `null` |
| 4 | `['totally unrelated text','more noise']` | `null` |
| 5 | `['Coal','Tower']` | `{realm:null, map:'Coal Tower'}` (passe 2) |
| 6 | table de prod (`en.json` seul, `realmKeys = FALLBACK_REALMS`) : `['CROTUS PRENN ASYLUM','DISTURBED WARD']` ; `['DISTURBED WARD']` | `{realm:'Crotus Prenn Asylum', map:'Disturbed Ward'}` ; `{realm:null, map:'Disturbed Ward'}` |
| 7 | realms augmentés des dossiers `maps/Hens333`, `maps/KaiserAleex` (filtre `isRealRealmFolder`) : mêmes entrées que #6 | mêmes résultats (régression pollution : dossier « Disturbed Ward ») |
| 8 | realms augmentés (KaiserAleex, SamoelColt, Hens333) : `['SLEEPLESS DISTRICT',"TRICKSTER'S DELUSION"]` | `{realm:'Sleepless District', map:"Trickster's Delusion"}` |

Note : les tests construisent `normalizedI18n` depuis `en.json` avec la seule clé anglaise (pas la valeur localisée), et n'excluent pas `BUTTON_Continue` (inoffensif).

### 14.5 `ocr-pipeline.test.js` (3 tests, OCR réel + matcher)

Matcher : `reverseI18n`/`normalizedI18n` = `lowercase(key) → value` identiques.

| # | Entrée | Attendu |
|---|---|---|
| 1 | `map-name-crop-freddy-fazbears-pizza.png` ; table `{"freddy fazbear's pizza"}` ; realms `{'withered isle'}` ; lignes = `items.map(trim).filter(len>3)` | `map == "Freddy Fazbear's Pizza"`, `realm == 'withered isle'` |
| 2 | `map-name-crop-forgotten-ruins.png` ; table `{'forgotten ruins'}` ; realms `{'the decimated borgo'}` | `map == 'Forgotten Ruins'`, `realm == 'the decimated borgo'` |
| 3 | `loading-screen-70.png` en pleine frame (sans ROI) ; tables Forgotten Ruins + Freddy ; realm `withered isle` | `matchLines(lines) == null` (les lignes de tip ne doivent pas matcher via le flou) |

### 14.6 `endgame-detector.test.js` (OCR réel ; `new EndgameDetector(ocr, [])` → mot-clé `continue`)

| Entrée | Attendu |
|---|---|
| `endgame-public-scoreboard`, `endgame-public-bloodpoints`, `endgame-custom-scoreboard`, `endgame-public-grade`, `endgame-public-level` | `seen == true` **et** `confident == true` |
| `lobby-public`, `gameplay-100`, `gameplay-public-2`, `offering-screen`, `loading-screen-100`, `loading-screen-70`, `lobby-custom`, `menu-open` | `seen == false` |
| frame SVG 1920×1080 fond `#111111`, texte blanc 36 px centré à (1700,1050) « CONTINUE » | `seen == true` (sanity) |
| idem « CONTINUED » | `seen == false` (mot entier) |
| `endgame-public-scoreboard` (sessions chaudes) | durée < 800 ms (≈ 230 ms seul ; plein-cadre ≈ 1,5 s) |

### 14.7 `lobby-classifier.test.js` (OCR réel)

| Entrée | `isCustomLobby` |
|---|---|
| `lobby-custom`, `lobby-custom-killer-2`, `lobby-custom-survivor`, `lobby-custom-one-player` | `true` |
| `lobby-public` | `false` |
| `gameplay-public-2`, `gameplay-100` (HUD + toast replay) | `false` |
| `endgame-public-scoreboard`, `endgame-custom-scoreboard` (« You » + ligne monnaie) | `false` |
| `menu-open` | `false` |

### 14.8 `realm-catalog.test.js` (hors périmètre, 3 tests, résumé)

`foldName("Léry's Memorial Institute") == 'lerys memorial institute'`, `foldName('The Decimated Borgo') == 'the decimated borgo'`, `foldName('Disturbed Ward') == 'disturbed ward'` ; `computeMapNameFolds(enKeys, FALLBACK_REALMS)` contient `disturbed ward`, ne contient ni `the macmillan estate`, `crotus prenn asylum`, `sleepless district`, `gideon meat plant` ; `isRealRealmFolder` faux pour `Disturbed Ward`/`disturbed ward`, vrai pour `Crotus Prenn Asylum`, `Sleepless District`, `Haddonfield`.

---

## 15. Pièges / décisions documentées (AGENTS.md + code)

1. **Le titre de map n'est imprimé que dans l'intro qui suit l'écran de chargement, jamais dessus** (`loading-screen-*` sans titre ; `map-name-crop-*` = gameplay). D'où : HUNTING n'OCR pas tant que la barre est visible (re-test barre toutes les `huntBarPollMs`), OCR limité à `huntOcrWindowMs` (20 s) après la dernière barre, cap `huntTimeoutMs` (120 s, les chargements publics attendent tous les joueurs). Un hunt ne démarre qu'après `barConfirmTicks` (2) sightings consécutifs (IDLE **et** MATCH_ACTIVE). Après un hunt sans map, le suivant lit à `huntBackoffPollMs` (1 s) jusqu'à confirmation. Raison : barres de réparation/soin en scène sombre (event Halloween) et onglet Quêtes passaient le test de barre ; l'ancien hunt OCRait toutes les 350 ms pendant 45 s ⇒ ~45 % CPU plusieurs fois par match. Un test « écran statique par différence de frames » a été mesuré et rejeté (gameplay sombre/lent ≈ écran de chargement fixe : écart ~0.1-0.2 niveaux de gris).
2. **Détection de fin de match = opt-in** (`endgameDetection`, défaut `false`). Off : aucune OCR de fin, une barre en MATCH_ACTIVE ne fait que lancer un hunt, la map reste jusqu'à remplacement. On : lecture « CONTINUE » (15 langues) ou barre mid-match (« missed endgame screen ») efface l'overlay. Faux positif connu du 2e chemin : scène sombre + barre d'action (réparer/soigner/décrocher) en bas passe `hasFilledProgressBar` (reproduit sur les deux fixtures gameplay à 25 % de luminosité). `onMatchEnded(reason)` transporte la raison (chemin + texte/confiance OCR) jusqu'au log debug renderer. Off ⇒ MATCH_ACTIVE ne repasse jamais en IDLE ⇒ le flag « lobby custom » n'est pas rafraîchi entre matchs.
3. **`detectorOwnsOverlay`** : une fin de match ne peut effacer qu'une map posée par le détecteur (cycle fantôme : faux positif chargement → timeout de hunt → faux positif endgame effacerait une map choisie à la main). `releaseOverlay()` sur tout changement manuel de map (`main-window.js:114`) ; la détection continue.
4. **Endgame : 1 lecture confiante (≥ 0.85) suffit ; une lecture bas-confiance exige une 2e consécutive** (des pixels de gameplay dans le coin CONTINUE s'OCRisent parfois en texte).
5. **HUNTING : 2 lectures identiques** (clé complète). `pendingKey` n'est remis à nul que par une barre, pas par une lecture vide.
6. **Barre de chargement** : luminance seule (couleur-agnostique : events reskinnent en rouge/orange/vert, mesure ~20-30 de luma moyenne ; un test « frame globalement sombre » les rate). Trois gardes : largeur bornée [0.20,0.60], isolation (lignes voisines quasi vides), **plateau** (rectangle plein ≠ spike de texte). Le plateau a été ajouté après un vrai faux positif IDLE→HUNTING sur les écrans de boot de DBD (tip/save/warning = ligne de texte centrée dans la même bande). Ratio 0.6 volontairement lâche (bruit par ligne des captures compressées) : barres réelles 0.65-1.5 % de H, texte < 0.4 %.
7. **Roster lobby par forme** (≥ 6 lettres, ≤ 4 mots, casse mixte, conf ≥ 0.9, ≥ 2 lignes) car PaddleOCR lit les libellés HUD/perks (« DISTRACTION », « ASSIST ») et toasts replay dans le même coin ; le ROI descend à 0.45 de H (roster observé jusqu'à ~0.39).
8. **Le détecteur de customs (`detectInCustoms=false`)** : lobby classé custom → HUNTING passe directement en MATCH_ACTIVE « skip » (pas d'OCR map, suivi de la fin via `_tickIdle` ; au prochain chargement : retour IDLE pour rafraîchir le flag, ce qui demande 2 nouveaux sightings). Le flag n'est mis à jour qu'en IDLE/skip sur les ticks **sans** barre ; `detectInCustoms=true` ⇒ aucune OCR roster (flag forcé `false`).
9. **Realm vs map** : `OcrMatcher` ne rapporte qu'une map ; un realm n'est que contexte. realms = `FALLBACK_REALMS` ∪ dossiers photo qui ne sont **pas** des noms de map. Certains créateurs (KaiserAleex, SamoelColt) nomment « Disturbed Ward » (une MAP) le dossier de Crotus Prenn Asylum : l'admettre classerait la ligne de chargement comme realm et la map deviendrait indétectable. Ne jamais mettre un nom de map dans `FALLBACK_REALMS` ; ajouter les nouveaux realms DLC (ex. `sleepless district`) à `FALLBACK_REALMS`.
10. **Le modèle OCR ne doit pas être pré-traité** : `preprocess-map-crop.js` (flou + seuil, calé tesseract) supprimé ; PaddleOCR lit le crop brut plus précisément. Ne pas le réintroduire (l'ancien pipeline transformait herbe/marais en centaines de fragments de bruit, cf. fixtures pipeline).
11. **Confiance 0-1** (tesseract : 0-100) ; `CONFIDENT_MIN = 0.85`.
12. **Mode keybind** : aucun tick de fond (spikes de lag signalés en match). Première lecture gagnante (pas de double confirmation : l'utilisateur l'a demandé, une erreur est visible et corrigée en rappuyant). Appui pendant une rafale = réarme la deadline (pas de 2e boucle). Switch Auto-detect requis.
13. **Sessions ONNX** conservées entre matchs, libérées seulement par `stopAutomatic()` ; `dispose` n'attend pas les téléchargements en cours. Le détecteur porte un id de génération pour qu'un OCR tardif d'une boucle arrêtée ne déclenche aucun callback.
14. **`cropRect`** : origine arrondie vers le bas, taille clampée (l'arrondi des deux débordait à 1366 px de large et bloquait l'endgame detector).
15. **Capture brute RGBA** de `toRaw()` (pas d'aller-retour PNG par tick). Sharp est « OK sous Node standard » mais problématique sous Electron/Linux (GLib) : `screen-state.js`/`frame.js`/debug crop restent à migrer — non pertinent pour Rust mais explique le coût des crops.
16. **Quirks à conserver ou corriger consciemment** : (a) `show-map-command` ne retire que l'apostrophe ASCII ; les clés i18n anglaises contiennent `’` (U+2019, ex. `Azarov’s Resting Place`) et `'` (ex. `Wreckers' Yard`) → clé envoyée `Autohaven Wreckers/Wreckers Yard` ; le renderer résout via `foldName`. (b) `MapDetector.stop()` ne stoppe rien (`releaseOverlay` seulement). (c) `_loadI18n` en échec laisse `ocrMatcher = null`. (d) `BAR_*` : `H` de la frame entière pour offset/band/plateau. (e) En mode `skip`, `_tickIdle` classe le lobby sur chaque frame sans barre, gameplay compris. (f) Une frame `null` ne remet pas `_barSightings` à 0 en IDLE. (g) `_skipMatchActive` n'est pas initialisé au constructeur.

---

## 16. Notes de portage Rust

- **Pixels** : implémenter le gris §4.3 (LUT lin sRGB 256 entrées ; `enc` par LUT ou formule). Ne pas utiliser une luma directe sur les octets sRGB (ex. `image::imageops::grayscale`, comportement non vérifié ici) : écart notable sur fonds colorés sombres (cf. test synthétique §14.1 #6). Ne traiter que la bande y ≥ 0.75·H, x ∈ [0.15·W, 0.85·W[ ; ignorer alpha.
- **Chaînes** : `JSlen` = unités UTF-16 pour `length` (seuils 3/4/5/6, `MAX_DIST`, préfiltre de longueur) et pour l'index de `levenshtein` ; équivalent à `chars().count()` pour le BMP ; pour être strict, travailler sur `encode_utf16()`. `\p{L}` = `regex` `\p{L}` (pas `is_alphabetic`).
- **Ordre** : `IndexMap`/`IndexSet` pour `reverseI18n`, `normalizedI18n`, `realmKeys` ; serde_json avec `preserve_order` ; tri des fichiers i18n.
- **Asynchronisme** : une tâche `tokio` par détecteur + `AtomicU64` de génération vérifié après chaque `.await` ; pas d'abort des inférences en vol (comportement amont). Callbacks (`on_map_detected`, `on_match_ended`) protégés par la génération de l'orchestrateur.
- **OCR** : interface `recognize(frame, roi) -> Vec<{text, confidence in 0..1}>` ; la confiance doit rester sur l'échelle 0-1 (seuils 0.85 et 0.9 liés à PaddleOCR). Le résultat de `ocr_pipeline` (§14.5) dépend du moteur : valider avec le même modèle.
- **Capture** : équivalent `Window.all()` + titre (sous-chaîne insensible à la casse, `deadbydaylight` / `dead by daylight`) + capture RGBA de la fenêtre (ex. crate `xcap`) ; garder le cache de fenêtre + invalidation sur erreur.
- **Événements** : conserver les noms IPC/payloads du §1.2 (ou leur équivalent Tauri) ; `show-map-command` envoie une `String`, `map-detector-clear` la raison.
