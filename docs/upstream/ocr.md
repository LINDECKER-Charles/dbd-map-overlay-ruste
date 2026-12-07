# Moteur OCR PaddleOCR (upstream) : spécification de portage Rust

Cible : réimplémenter le pipeline en Rust avec `ort` + crate `image`, sans relire le JS.

- Upstream : `F:\Git\dbd-map-overlay-upstream`, commit `8b0f9ad` (2026-10-24), `package.json` v1.7.2.
- Runtime d'inférence JS : paquet npm `paddleocr` (`package.json:104`, plage `^1.2.0`, **pas de lockfile**), sur `onnxruntime-node ^1.30.0` (`package.json:103`).
- Sources du paquet lues : `paddleocr@1.2.0` (publié 2026-07-03, seule version satisfaisant `^1.2.0` à la date du commit upstream) et `paddleocr@1.2.1` (2026-11-08, ce qu'installe un `npm install` actuel). Référence de ce document = **1.2.0** ; deltas 1.2.1 en §4.8. Détection, géométrie et `image.ts` sont identiques entre les deux (`diff -rq` sur `src/`).
- Les citations `src/...` sans préfixe désignent le paquet `paddleocr` (tarball npm, dossier `src/` livré dans le paquet). Les citations app sont relatives au dépôt upstream. Les numéros de ligne ont été relevés sur les fichiers réels.
- Modèles ONNX inspectés directement (parseur protobuf maison, aucun code exécuté) : les 6 modèles téléchargés depuis HuggingFace.

---

## 1. Vue d'ensemble

```
detector (map-detector.js, endgame-detector.js, lobby-classifier.js)
   └─ OcrService.recognize(frame, {language?, roi?})            ocr-service.js:89
        ├─ framePixels(frame, roi)  → RGB8 cropé                frame.js:75     (thread pool sharp)
        └─ postMessage({recognize, pixels}) au Worker           ocr-service.js:96-98
             └─ ocr-worker.js → OcrEngine.recognize(pixels, lang)   ocr-engine.js:149
                  ├─ file d'attente série (1 frame à la fois)       ocr-engine.js:171-175
                  ├─ pour chaque clé de reco de la langue : service = PaddleOcrService (det + rec)
                  │    results = service.recognize(pixels)          → boîtes + texte + confiance
                  │    parsed  = service.processRecognition(results)→ filtre ≥0.5, regroupe en lignes
                  └─ retourne { items: parsed.lines.flat(), text: parsed.text }
```

Résultat renvoyé à l'appelant : `{ items: [{text, confidence, box}], text }` (§2.8).

---

## 2. Côté application

### 2.1 `frame.js` (cadrage et conversion RGB)

Un « frame » est soit un `Buffer` encodé (PNG/JPEG des fixtures, CLI), soit une capture brute `{data, width, height, channels}` (RGBA, issue de node-screenshots `toRaw()`).

- `isRawFrame` (`frame.js:15`) : objet non-Buffer avec `data` et `width`/`height` entiers.
- `toSharp` (`frame.js:23-29`) : `channels = frame.channels || Math.round(data.length / (width*height))` (`frame.js:25`) ; sinon `sharp(frame)` (décodage).
- `frameSize` (`frame.js:32`) : taille directe pour un brut, `metadata()` pour un encodé.
- **`cropRect(frameWidth, frameHeight, roi)`** (`frame.js:52-66`), arithmétique en f64 (doubles JS) :
  - `clamp01(v) = min(max(v || 0, 0), 1)` (`frame.js:53`) → `x`, `y` (`undefined`/NaN → 0).
  - `boxWidth = roi.width ?? (1 - x)`, `boxHeight = roi.height ?? (1 - y)` (`frame.js:56-57`). `??` ne remplace que `null`/`undefined` : un `width: 0` est conservé (puis relevé à 1 ci-dessous). `width`/`height` ne sont **pas** clampés à [0,1].
  - `left = min(floor(W*x), max(0, W-1))`, `top = min(floor(H*y), max(0, H-1))` (`frame.js:58-59`) : **floor** sur l'origine.
  - `width = max(1, min(round(W*boxWidth), W - left))`, `height = max(1, min(round(H*boxHeight), H - top))` (`frame.js:63-64`) : **round** sur la taille (JS `Math.round` = arrondi vers +inf sur .5 ; pour des valeurs positives, identique à `f64::round`), puis bornage au reste du cadre.
  - Piège f64 : `1 - 0.9 = 0.09999999999999998`, `1 - 0.85 = 0.15000000000000002`, `1 - 0.75 = 0.25`. Reproduire littéralement `1.0 - 0.9` et non `0.1`.
- **`framePixels(frame, roi?)`** (`frame.js:75-87`) : si `roi`, `extract(cropRect(...))` sur le frame d'origine ; puis `.toColourspace('srgb').removeAlpha().raw()` → `{width, height, data}` RGB 8 bits entrelacé, 3 canaux (`frame.js:81-86`). L'alpha est simplement supprimé (pas de composition). Un PNG gris/palette/RGBA est converti en sRGB 3 canaux. Équivalent Rust : `DynamicImage::crop_imm(...).to_rgb8()`, ou découpe directe du buffer RGBA en ignorant le 4e octet.
- Ordre des canaux brut : RGBA (AGENTS.md:116). `framePixels` ne permute rien.

Pas de pré-traitement d'image (blur/seuil) : « Images are fed to the engine raw » (AGENTS.md:119). Ne pas en ajouter.

### 2.2 Catalogue des modèles (`model-catalog.js`)

Constantes verbatim :

| Constante | Valeur | Ligne |
|---|---|---|
| `BASE_URL` | `https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0` | `model-catalog.js:16` |
| `MIRROR_BASE_URL` | `''` (vide ; surchargé par la variable d'env `OCR_MODEL_MIRROR`) | `model-catalog.js:33` |
| `HUGGINGFACE_BASE_URL` | `https://huggingface.co/PaddlePaddle` | `model-catalog.js:43` |

Modèles (`bytes` = taille de l'**archive tar** officielle ; `kind` : `detection` ne nécessite pas de dictionnaire, `recognition` oui) :

| Clé | `id` | `url` (tar) | `bytes` catalogue | Plancher 0.9× | Taille réelle `inference.onnx` (HF, mesurée) | Lignes |
|---|---|---|---|---|---|---|
| (détection) | `PP-OCRv5_mobile_det` | `${BASE_URL}/PP-OCRv5_mobile_det_onnx_infer.tar` | 4843520 | 4359168 | 4826518 | `model-catalog.js:87-92` |
| `default` | `PP-OCRv5_mobile_rec` | `${BASE_URL}/PP-OCRv5_mobile_rec_onnx_infer.tar` | 16701440 | 15031296 | 16534782 | `:103-108` |
| `latin` | `latin_PP-OCRv5_mobile_rec` | `${BASE_URL}/latin_PP-OCRv5_mobile_rec_onnx_infer.tar` | 8069120 | 7262208 | 8042023 | `:109-114` |
| `cyrillic` | `cyrillic_PP-OCRv5_mobile_rec` | `${BASE_URL}/cyrillic_PP-OCRv5_mobile_rec_onnx_infer.tar` | 8079360 | 7271424 | 8048799 | `:115-120` |
| `korean` | `korean_PP-OCRv5_mobile_rec` | `${BASE_URL}/korean_PP-OCRv5_mobile_rec_onnx_infer.tar` | 13537280 | 12183552 | 13418787 | `:121-126` |
| `thai` | `th_PP-OCRv5_mobile_rec` | `${BASE_URL}/th_PP-OCRv5_mobile_rec_onnx_infer.tar` | 7915520 | 7123968 | 7891015 | `:127-132` |

Plancher = `floor(bytes * 0.9)` (`model-store.js:147-149`). Les onnx réels sont à ~99,7 % de l'archive, donc au-dessus du plancher.

**Code de langue (valeurs du réglage `ocrLanguage`, codes tesseract) → clé de reco** (`LANGUAGE_TO_RECOGNITION`, `model-catalog.js:145-160`) :

| Codes | Clé |
|---|---|
| `eng`, `deu`, `fra`, `spa`, `ita`, `por`, `pol`, `tur` | `latin` |
| `rus` | `cyrillic` |
| `kor` | `korean` |
| `tha` | `thai` |
| `jpn`, `chi_sim`, `chi_tra` | `default` |

- `FALLBACK_ORDER = ['latin', 'cyrillic', 'korean', 'thai', 'default']` (`model-catalog.js:166`).
- `recognitionModelsFor(language)` (`:172-175`) : `LANGUAGE_TO_RECOGNITION[(language || '').trim()]` → `[key]`, sinon copie de `FALLBACK_ORDER` (cas `'all'`, `''`, code inconnu).
- `isSupportedLanguage` (`:178`) : `hasOwnProperty` sur la table (donc `'all'` = faux).
- `assetsForRecognitionKey(key)` (`:186-190`) : `[DETECTION_MODEL, RECOGNITION_MODELS[key]]`, sinon `Error('Unknown recognition model key: ${key}')`.
- Valeur par défaut du réglage : `(this.settings.get('ocrLanguage') || 'all').trim()` (`map-detector.js:251`).
- Notes de validation de l'upstream (`model-catalog.js:140-143`) : le modèle latin ignore cyrillique/CJK ; le cyrillique lit encore le latin (~0,99) ; seul `default` lit japonais et chinois.

**Ordre des sources** (`sourcesForAsset`, `model-catalog.js:57-84`) :

1. Miroir si `process.env.OCR_MODEL_MIRROR || MIRROR_BASE_URL` non vide : `{kind:'files', base: mirror.replace(/\/+$/,'') + '/' + asset.id, onnx:'inference.onnx', dictionary:'dict.txt', dictionaryFormat:'txt', attempts:2}`.
2. HuggingFace : `{kind:'files', base: 'https://huggingface.co/PaddlePaddle/<asset.id>_onnx/resolve/main', onnx:'inference.onnx', dictionary:'inference.yml', dictionaryFormat:'yml', attempts:2}`. Exemple : `https://huggingface.co/PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx` (HTTP 200 vérifié).
3. Archive officielle : `{kind:'tar', label:'official archive', url: asset.url, attempts:3}`. Dernier recours : CDN chinois dont le handshake TLS est coupé pour Node sur certains réseaux (AGENTS.md:114).

Remarque portage : reqwest/rustls ne présente pas forcément le même défaut que Node ; garder néanmoins l'ordre (garde-fou testé : `model-catalog.test.js:51`).

### 2.3 `model-store.js` (téléchargement, cache, dictionnaire)

Disposition disque : `<modelsDir>/<model-id>/inference.onnx` (+ `dict.txt` pour les modèles de reco).

- `defaultModelsDir()` (`model-store.js:32-39`) : `OCR_MODELS_DIR` si défini ; Windows `%APPDATA%\dbd-map\ocr-models` (repli `~\AppData\Roaming`) ; sinon `${XDG_CONFIG_HOME || ~/.config}/dbd-map/ocr-models`. En app : `process.env.OCR_MODELS_DIR || path.join(app.getPath('userData'), 'ocr-models')` (`map-detector.js:88`).
- Constantes (`model-store.js:114-124`) : `DEFAULT_SOURCE_ATTEMPTS = 3`, `RETRY_BACKOFF_MS = 1500`, `IDLE_TIMEOUT_MS = 30000`, `MIN_SIZE_RATIO = 0.9`.
- `fetchBuffer` (`:136-144`) : GET `arraybuffer`, `timeout: 30000` (axios Node : délai d'inactivité de socket, pas une borne globale), `maxRedirects: 5`, progression via `onDownloadProgress`. En Rust : `connect_timeout` + `read_timeout` de 30 s (pas `timeout()` global), 5 redirections max, flux avec compteur d'octets.
- `isPermanent(err)` (`:131-134`) : statut HTTP 401, 403 ou 404 (HuggingFace répond 401 pour un dépôt inconnu).
- `minimumModelBytes(asset) = asset.bytes ? floor(bytes*0.9) : 0` (`:147`) ; `needsDictionary(asset) = asset.kind === 'recognition'` (`:152`).
- **`fetchFromSource(asset, source, onProgress)`** (`:168-208`) :
  - Progression : `{modelId: asset.id, receivedBytes: event.loaded, totalBytes: event.total || asset.bytes}` pour le téléchargement de l'onnx uniquement (`:169-175`, `:179`).
  - `files` : GET `${base}/${onnx}` (onnx), puis GET `${base}/${dictionary}` sans progression. Si cette 2ᵉ requête échoue : erreur **permanente** (401/403/404) → `dictionary = null` ; toute autre erreur est relancée (`:181-189`). Format `yml` → `readDictionary(raw)` ; format `txt` → `raw.toString('utf-8').split(/\r?\n/)` (le `dict.txt` miroir contient déjà la classe espace finale).
  - `tar` : GET de l'archive, `extractTarEntries`, `pickEntry(entries,'inference.onnx')`, `dictionary = readDictionary(pickEntry(entries,'inference.yml'))` (`:192-197`).
  - Validations (`:200-206`) : onnx < plancher → `Error('truncated model: got N bytes, expected at least M')` ; modèle de reco sans dictionnaire non vide → `Error('recognition model came without its dictionary')`. Ces erreurs ne sont pas « permanentes » : elles sont réessayées dans la même source.
- **Lecteur ustar** (`:45-77`) : pas de dépendance `tar`.
  - Blocs de 512 octets ; boucle `while (offset + 512 <= len)` ; un bloc entièrement nul = fin d'archive (`:61-64`).
  - Nom = 100 premiers octets jusqu'au NUL, `replace(/^\.?\//, '')` (`:66`) ; **le champ `prefix` (offset 345) n'est pas lu**, ni les noms longs GNU/PAX.
  - Taille = `parseInt(octal 12 octets @124, 8) || 0` (`:67`) ; pas de base-256.
  - Type @156 : fichier si `0` (NUL) ou `48` (`'0'`) (`:70`). Ignorés : entrées dont le nom contient `PaxHeader` ou `__MACOSX`, ou dont le basename commence par `._` (`:71`).
  - Avance : `offset = dataStart + ceil(size/512)*512` (`:74`).
  - `pickEntry(entries, basename)` : première entrée dont le `basename` vaut la cible, sinon `Error('Entry "<n>" not found in the model archive')` (`:79-84`). Équivalent Rust : crate `tar` + comparaison du basename ; filtrer pareillement.
- **`readDictionary(ymlBuffer)`** (`:98-106`) : `yaml.load(utf8)` ; `parsed?.PostProcess?.character_dict` ; `undefined` → `null` (pas une erreur : cas détection) ; non-tableau → `Error('inference.yml has a malformed PostProcess.character_dict')` ; sinon `dict.map(String).concat([' '])`. **La classe espace finale `' '` est ajoutée systématiquement** (le yml PaddleX l'omet : v5 default = 18383 entrées listées pour 18385 classes de sortie, `model-store.js:88-91`). Le yml contient aussi des ancres/alias YAML (`&id001`/`*id001` dans `Hpi`) : utiliser un vrai parseur YAML (pas un grep). Les entrées ambiguës sont citées par PyYAML (`'0'`, `'!'`, `''''` = apostrophe). Dans tous les yml vérifiés : aucune entrée vide, aucune entrée espace.
- **Invariant à asserter en Rust** : `len(dict_final) + 1 == nombre_de_classes_du_modèle` (voir §3.6 pour les 5 modèles).
- Classe `ModelStore` :
  - `has(assetOrId)` (`:237-250`) : `stat(<dir>/inference.onnx).size` (absent → faux) ; `size < minimumModelBytes(asset)` → faux ; si reco et `dict.txt` absent → faux. Avec un simple id (pas de `bytes`) seule l'existence compte.
  - `load()` (`:256-264`) : `null` si `!has` ; sinon `{modelPath, dictionary}` avec `dictionary = dict.txt.split(/\r?\n/)` si présent, sinon `null`. Le `dict.txt` est écrit via `dictionary.join('\n')` **sans saut de ligne final** : la dernière ligne est donc `' '` (un espace). Ne jamais `trim()` ni retirer la dernière « ligne vide ».
  - `remove(id)` (`:271-273`) : `rm -rf <dir>`.
  - `_write(asset, {onnx, dictionary})` (`:281-290`) : `mkdir -p` ; supprime l'ancien `inference.onnx` ; écrit `dict.txt` **d'abord** si `dictionary` ; écrit `inference.onnx.tmp` puis `rename` → `inference.onnx` en dernier. `has()` s'appuyant sur `inference.onnx`, une interruption laisse « rien » ou « complet ». Un `.tmp` orphelin n'est pas nettoyé.
  - **`ensure(asset, onProgress)`** (`:299-335`) : cache (`load`) ; sinon, pour chaque source (dans l'ordre) et pour `attempt` de 1 à `source.attempts || 3` : fetch → `_write` → `load` (échec `'model written but not readable back'`). En cas d'échec : message ajouté à `failures` (`"<label>: <message>"`), `isPermanent` → `break` (passe à la source suivante) ; sinon si `attempt < attempts` → `sleep(1500 * attempt)` ms. Tout échoué : `Error('Could not download OCR model <id>. Tried <n> attempt(s): <failures joined " | ">')` avec `code = 'OCR_MODEL_DOWNLOAD_FAILED'` (`:332-334`).
  - Logs : `ModelStore: fetching <id> from <label> (attempt a/n)` ; `ModelStore: <id> ready from <label> in <ms> ms (<n> dictionary entries)`.
- Concurrence : `OcrEngine._create` lance `ensure` de la détection et de la reco **en parallèle** (`Promise.all`, `ocr-engine.js:112`). Aucun verrou inter-processus.

### 2.4 `OcrEngine` (sessions, file d'attente, cycle de vie)

`ocr-engine.js` (s'exécute dans le Worker ; aussi en processus avec `OCR_IN_PROCESS=1`).

- `loadRuntime()` (`:46-60`) : `require('onnxruntime-node')`, `ort.env.logLevel = 'error'` **avant** la 1ʳᵉ session (`:53`), `require('paddleocr')` → `PaddleOcrService`. Tout échec (DLL manquante, VC++ redist absent sous Windows) → erreur `code = 'OCR_NATIVE_LOAD_FAILED'` (`:58`). Mémoïsé.
- Un `PaddleOcrService` (= session détection + session reco) **par clé de reco**, dans `Map<key, Promise<service>>` (`:76`), créé paresseusement (`_service`, `:96-106`) ; une promesse en échec est retirée de la map (le prochain appel réessaie).
- `prepare(language)` (`:89-93`) : `_service(key)` séquentiel pour chaque clé de `recognitionModelsFor(language)`.
- `_create(key)` (`:108-138`) :
  1. `assets = assetsForRecognitionKey(key)`, `Promise.all(ensure)` → `[detection, recognition]`.
  2. `fs.readFileSync` des deux `.onnx` → `ArrayBuffer` exact (`slice(byteOffset, byteOffset+byteLength)`, `:115`).
  3. `PaddleOcrService.createInstance({ort, modelPreset:'PP-OCRv5_mobile', detection:{modelBuffer}, recognition:{modelBuffer, charactersDictionary: recognition.dictionary}})` (`:118-126`).
  4. Si `createInstance` jette : les deux dossiers de modèles sont **supprimés** (`store.remove`), erreur `OCR_MODEL_CORRUPT` (`:127-135`) ; le prochain essai retélécharge. Message : `OCR model "<key>" could not be loaded and was removed for re-download: <cause>`.
  - Le modèle de détection est donc rechargé dans **chaque** service : une session de détection par clé de reco (en mode `all`, jusqu'à 5 paires de sessions).
- `recognize(pixels, language)` (`:149-168`) : capture l'`epoch` ; met en file `_enqueue` (`:171-175`, `queue.then(task, task)` : série stricte, une erreur ne bloque pas la file). Dans la tâche : `stale()` (jette `OCR_DISPOSED` si `epoch` a changé, `:151-153`) ; pour chaque clé de `recognitionModelsFor(language)` : `service = await _service(key)` ; `stale()` ; `results = await service.recognize(pixels)` ; `parsed = service.processRecognition(results)` ; `items = (parsed.lines || []).flat()` ; mémorise le premier résultat (`first`, même vide) ; **retourne dès que `items.length > 0`** (`:164`) ; sinon passe à la clé suivante. Fin de boucle : `first || {items:[], text:''}`.
  - Retour : `{items, text: parsed.text || ''}`.
- `dispose()` (`:187-197`) : vide la map, `epoch++`, et pour chaque promesse de service : `then(service => enqueue(() => _destroy(service)))` (destruction après la frame en cours ; si le service n'est pas encore prêt, il est détruit à son arrivée ; ne **jamais** attendre un téléchargement). Les tâches en file d'avant `dispose` sont rejetées en `OCR_DISPOSED`. `_destroy` (`:199-207`) : `service.destroy()` (ou `dispose()`), erreurs seulement journalisées.
- `whenIdle()` (`:210-212`) pour tests/arrêt.

Codes d'erreur (`ocr-engine.js:21-30`, `ocr-service.js:34`, `map-detector.js:272-285`) :

| Code | Origine | Effet / message UI |
|---|---|---|
| `OCR_NATIVE_LOAD_FAILED` | `loadRuntime` | Moteur non démarrable ; Windows : installer VC++ 2015-2022 x64 ; réessayer ne sert à rien |
| `OCR_MODEL_DOWNLOAD_FAILED` | `ModelStore.ensure` | Détection reste off tant que le téléchargement échoue |
| `OCR_MODEL_CORRUPT` | `_create` (runtime refuse les fichiers) | Modèle supprimé, retéléchargé au prochain essai |
| `OCR_DISPOSED` | `recognize` en file avant `dispose` | `ocr-service.js:189` réexporte `ERROR_CODES` du moteur (spread) : le code **passe tel quel** dans `_sendModelError` (message générique `The OCR engine failed (...)`). Il n'atteint en pratique l'UI que si l'erreur survient pendant une génération encore vivante (`live()`, `map-detector.js:374-376`, `:421-423`) ; `stopAutomatic` incrémente la génération avant `dispose`, donc il est normalement supprimé |
| `OCR_WORKER_FAILED` | `ocr-service.js:34` | Thread worker mort ou impossible à démarrer ; l'appel suivant en recrée un |
| `OCR_ERROR` | `map-detector.js:274` | Tout autre code/erreur inconnu |

`_sendModelError` (`map-detector.js:272-286`) mappe un code absent de `Object.values(ERROR_CODES)` (export de `ocr-service.js`, soit les 4 codes du moteur + `OCR_WORKER_FAILED`) vers `OCR_ERROR`. Statut UI : `{state:'downloading'|'ready'|'error', code?, modelId?, message, receivedBytes?, totalBytes?}` ; la progression est limitée à un envoi toutes les 500 ms (`map-detector.js:93-98`). Un succès après erreur renvoie `ready` (`_noteOcrWorking`, `map-detector.js:289-293`).

### 2.5 `OcrService` et worker

- `OcrService({modelsDir, language, onDownloadProgress, inProcess})` (`ocr-service.js:56-60`) : `language` par défaut `'all'` ; peut être une fonction (relue à chaque appel) ; `inProcess = inProcess ?? (OCR_IN_PROCESS === '1')`.
- `prepare(language?)` (`:77-79`) → appel `prepare`. Lancé en parallèle de la boucle de détection au démarrage (`map-detector.js:417-425`).
- `recognize(frame, {language, roi})` (`:89-98`) : `lang = language || this._language()` ; `pixels = framePixels(frame, roi)` ; en mode worker : copie dans un `Uint8Array` propre et **transfert** de son `ArrayBuffer` (pas de seconde copie) ; message `{id, type:'recognize', language, pixels:{width,height,data}}`.
- Worker (`ocr-worker.js`) : protocole en entrée `{id, type:'prepare', language}`, `{id,type:'recognize',language,pixels}`, `{id,type:'dispose'}` ; sortie `{id, ok:true, result}` ou `{id, ok:false, error:{message, code}}` ; messages de progression `{type:'progress', progress:{modelId, receivedBytes, totalBytes}}` (`ocr-worker.js:1-18` du docblock, handlers `:27-31`, boucle `:33-45`). Type inconnu → `error:{message:'Unknown OCR worker request: <t>'}`. `result === undefined` → `null`.
- Cycle de vie du worker : créé au premier appel (`Worker(WORKER_SCRIPT, {workerData:{modelsDir}})`, `ocr-service.js:147-156`), `unref()` hors requête (`ref()` pendant une requête en cours, `:142` et `:166`) ; sur `error`/`exit` : tous les appels en attente rejetés avec `OCR_WORKER_FAILED` (`OCR worker crashed: ...` / `OCR worker exited (code N)`) et `_worker = null` (le suivant en recrée un) (`:172-178`) ; démarrage impossible : `Could not start the OCR worker: ...` (`:135`). `dispose()` : si aucun worker → no-op ; sinon appel `dispose` (les sessions sont libérées, le thread reste). `close()` (`:181-186`) : dispose du moteur local puis `worker.terminate()`.
- Pourquoi un worker : l'inférence bloquait la boucle d'événements 143-238 ms par appel (AGENTS.md:116). En Rust : thread dédié + canal ; ou `spawn_blocking`.
- Les sessions ne sont libérées (`destroy()`) que sur `stopAutomatic` (interrupteur coupé / changement de langue), jamais entre deux matchs (AGENTS.md:117 ; `map-detector.js:431-443`). Le détecteur porte une génération (`_generation`) pour ignorer les OCR tardifs.

### 2.6 Options passées par l'app au runtime `paddleocr`

Seul appel : `ocr-engine.js:118-126`.

```js
PaddleOcrService.createInstance({
  ort,                                  // module onnxruntime-node (env.logLevel='error')
  modelPreset: 'PP-OCRv5_mobile',
  detection:   { modelBuffer: ArrayBuffer },
  recognition: { modelBuffer: ArrayBuffer, charactersDictionary: string[] /* dict.txt + ' ' */ },
});
```

- **Aucune** autre option : pas de `textlineOrientation` (pas de classifieur 0/180°), pas d'`ordering`, `charWhiteList`, `onProgress`, `padding`.
- `service.recognize(pixels)` sans second argument (`ocr-engine.js:160`) ; `service.processRecognition(results)` sans options (`:161`) → seuils par défaut (§4.7).
- `InferenceSession.create(modelBuffer)` sans `SessionOptions` : fournisseur CPU, optimisation de graphe par défaut, nombre de threads par défaut d'ORT. Le niveau de log ORT est `error`.
- Effet de `modelPreset: 'PP-OCRv5_mobile'` : voir fusion des options au §4.1.

### 2.7 Régions (ROI) utilisées par les appelants (contexte pour les tests)

- `MAP_NAME_ROI = {x:0, y:0.65, width:0.85, height:0.30}` (`src/core/map-detector/rois.js:11`).
- Fin de partie : `{x:0.75, y:0.90, width:1-0.75, height:1-0.90}` (`endgame-detector.js:7-15`) ; `CONFIDENT_MIN = 0.85`.
- Lobby : `{x:0.85, y:0, width:1-0.85, height:0.45}` (`lobby-classifier.js:8-15`) ; filtres : ≥6 lettres, confiance ≥0.9, ≥2 lignes.
- Consommation map-name : `items.map(i => i.text.trim()).filter(t => t.length > 3)` (`map-detector.js:511`).

### 2.8 Forme exacte du résultat

`OcrService.recognize` → promesse de :

```
{
  items: [                                   // ordre = sortie de processRecognition (lignes aplaties)
    {
      text: string,                          // concaténation des classes CTC, non trimée
      confidence: number,                    // 0..1, moyenne des probas max des pas émis
      box: {
        x: int, y: int, width: int, height: int,         // boîte englobante, pixels du CROP (pas du plein cadre)
        points: [{x,y},{x,y},{x,y},{x,y}]                // TL, TR, BR, BL (entiers, clampés au crop)
      },
      textlineOrientation: undefined                      // clé présente, valeur undefined (jamais rempli ici)
    }, ...
  ],
  text: string                               // lignes jointes : ' ' dans une ligne, '\n' entre lignes ; '' si rien
}
```

Aucun item sous 0.5 de confiance (filtre de `processRecognition`, §4.7). Rien lu → `{items: [], text: ''}`. Les coordonnées sont relatives à l'image passée à l'inférence (le crop ROI).

### 2.9 Scripts

- `scripts/fetch-ocr-models.js` : options `--lang=<code|all>` (défaut `eng`), `--out=DIR` (défaut `defaultModelsDir()`). `all` = toutes les clés de `RECOGNITION_MODELS` ; assets dédoublonnés par `id` (détection partagée). Produit `<out>/<id>/{inference.onnx,dict.txt}` = disposition miroir. Affiche la progression en Mo ; code de sortie 1 si au moins un échec (les modèles déjà écrits restent en cache).
- `scripts/ocr-test.js` : `<image|dossier>` ; `--lang=` (défaut `all`), `--roi=x,y,w,h` (fractions), `--models-dir=` (`~` remplacé), `--repeat=N`. Dossier = `*.png|jpg|jpeg|webp` triés. Affiche `nom  t1/t2 ms  boxes=N` puis `texte (confiance.3f)` par item, ou `<nothing read>`. Utile pour le Rust : même CLI de comparaison.

---

## 3. Modèles ONNX (vérifiés par lecture du protobuf)

Fichiers téléchargés depuis HuggingFace (`PaddlePaddle/<id>_onnx/resolve/main/inference.onnx`).

| Modèle | Entrée | Sortie | Dernier nœud |
|---|---|---|---|
| `PP-OCRv5_mobile_det` | `x` float32 `[?, 3, ?, ?]` (3 dimensions dynamiques, `3` fixe) | `fetch_name_0` float32 `[N, C, H, W]` (dynamique ; en pratique `[1,1,H,W]`) | **`Sigmoid`** : carte de probabilité DB dans [0,1] ; aucun sigmoïde à appliquer |
| `*_rec` (les 5) | `x` float32 `[?, 3, 48, ?]` : **hauteur fixée à 48**, largeur dynamique | `fetch_name_0` float32 `[?, T, C]` | **`Softmax`** : probabilités ; **aucun softmax à appliquer** |

- ONNX : `ir_version` 6 (det) / 3 (rec), opset 11 (det) / 7 (rec) ; graphes « PaddlePaddle Graph in PIR mode ».
- Classes de sortie `C` et taille du dictionnaire (entrées de `character_dict` du yml, dénombrées sur les yml HF) :

| Modèle | `C` (dernière dimension) | `character_dict` du yml | Après ajout de `' '` |
|---|---|---|---|
| `PP-OCRv5_mobile_rec` (default) | 18385 | 18383 | 18384 (= C−1) |
| `latin_PP-OCRv5_mobile_rec` | 838 | 836 | 837 |
| `cyrillic_PP-OCRv5_mobile_rec` | 852 | 850 | 851 |
| `korean_PP-OCRv5_mobile_rec` | 11947 | 11945 | 11946 |
| `th_PP-OCRv5_mobile_rec` | 526 | 524 | 525 |

  Soit `C = len(yml) + 2` : index 0 = blank CTC, indices `1..len(yml)` = entrées du yml, dernier indice = espace (ajouté). Mapping : classe `i ≥ 1` → `dict_final[i-1]`.
- Yml détection (`PP-OCRv5_mobile_det`) : `PreProcess` `DetResizeForTest: {resize_long: 960}`, `NormalizeImage` mean `[0.485,0.456,0.406]` std `[0.229,0.224,0.225]` scale `1./255.` order `hwc` ; `DecodeImage img_mode: BGR` ; `PostProcess` : `DBPostProcess thresh: 0.3, box_thresh: 0.6, max_candidates: 1000, unclip_ratio: 1.5`. Yml reco : `DecodeImage img_mode: BGR`, `RecResizeImg image_shape [3,48,320]`, `CTCLabelDecode`. (Ce que fait `paddleocr` est la transposition de ces yml ; les presets du paquet recopient ces valeurs.)
- Le yml HF reco ne liste pas d'espace ; l'app l'ajoute.

---

## 4. Internes de `paddleocr@1.2.0` (référence)

Chemins relatifs à `package/src/` du tarball `paddleocr-1.2.0.tgz` (MIT). `Image` = classe de `core/image.ts` (RGB 3 canaux `Uint8Array`, entrelacé).

### 4.1 Fusion des options (ce qui s'applique réellement)

Constructeur `PaddleOcrService` (`pipelines/ocr.ts:60-88`) : `DEFAULT_PADDLE_OPTIONS` < options du preset `PP-OCRv5_mobile` < options app, par section `detection` / `recognition`. À chaque `recognize`, `DEFAULT_*_OPTIONS` < instance (`ocr.ts:167-189`, `DetectionService`/`RecognitionService` refusionnent aussi leurs défauts).

Preset `PP-OCRv5_mobile` (`pipelines/ocr-preset.ts:107-112`) = `PPOCRV5_DETECTION` (`:40-49`), `PPOCR_RECOGNITION` (`:62-67`), dictionnaire v5 (`:76-82`, `useSpaceChar: true`, `dictionaryLength: 18384`, `recognitionOutputClasses: 18385`, `:69-70`).

**Détection : valeurs effectives**

| Option | Valeur | Source |
|---|---|---|
| `channelOrder` | `"bgr"` | preset `ocr-preset.ts:41` (défaut `"rgb"`, `constants.ts:25`) |
| `maxSideLength` (`limit_side_len`) | `960` | `ocr-preset.ts:42` / `constants.ts:26` |
| `limitType` | `"max"` | `ocr-preset.ts:43` / `constants.ts:27` |
| `maxSideLimit` | `4000` | `ocr-preset.ts:44` / `constants.ts:28` |
| `textPixelThreshold` (`thresh`) | `0.3` | `ocr-preset.ts:45` / `constants.ts:29` |
| `boxScoreThreshold` (`box_thresh`) | `0.6` | `ocr-preset.ts:46` / `constants.ts:30` |
| `maxCandidates` | `1000` | `ocr-preset.ts:47` / `constants.ts:33` |
| `unclipRatio` | `1.5` | `ocr-preset.ts:48` / `constants.ts:32` |
| `mean` | `[0.485*255, 0.456*255, 0.406*255]` = `[123.675, 116.28, 103.53]` | `constants.ts:23` |
| `stdDeviation` (en réalité le **facteur d'échelle**) | `[1/0.229/255, 1/0.224/255, 1/0.225/255]` | `constants.ts:24` |
| `padding` | `0` (désactivé) | `constants.ts:22` |
| `scoreMode` | `"fast"` | `constants.ts:31` |
| `minimumAreaThreshold` | `20` | `constants.ts:34` |
| `dilationKernelSize` | `0` (pas de dilatation) | `constants.ts:37` |
| `boxType` | `"quad"` | `constants.ts:38` |
| `paddingBoxVertical`/`Horizontal` | `0.4` / `0.6` (**jamais lus** dans le code) | `constants.ts:35-36` |
| `inputShape` | `undefined` (modèle à H/W dynamiques) | `text-detection/service.ts:81-105` |

**Reconnaissance : valeurs effectives**

| Option | Valeur | Source |
|---|---|---|
| `channelOrder` | `"bgr"` | `ocr-preset.ts:63` (défaut `"rgb"`, `constants.ts:44`) |
| `outputSelectionStrategy` | `"ctc-logits"` | `ocr-preset.ts:64` |
| `imageHeight` | `48` | `ocr-preset.ts:65` / `constants.ts:46` |
| `imageWidth` | `320` | `ocr-preset.ts:66` / `constants.ts:47` |
| `mean` | `[127.5, 127.5, 127.5]` | `constants.ts:42` |
| `stdDeviation` (facteur) | `[1/127.5, 1/127.5, 1/127.5]` | `constants.ts:43` |
| `charactersDictionary` | dictionnaire app (`dict.txt`, `' '` final) | `ocr-engine.js:124` |
| `reverseText` | `false` | `constants.ts:49` |
| ordering | `sortByReadingOrder: true`, `sameLinePixelThreshold: 10` (`sameLineThresholdRatio` non défini) | `constants.ts:74-77` |
| process | `recognitionScoreThreshold: 0.5`, `lineMergeThresholdRatio: 0.5` | `constants.ts:79-82` |

Entrée requise : `charactersDictionary` non vide, sinon `Error('Recognition charactersDictionary is required...')` (`ocr.ts:249-256`).

### 4.2 Entrée → `Image` RGB

`normalizeInputToRgb({width,height,data})` (`core/input.ts:4-43`) : largeur/hauteur entiers > 0 ; `channels = data.length / (w*h)` entier dans 1..4 ; si 3 : utilisé tel quel (cas de l'app). 1 ou 2 canaux : gris dupliqué ; 4 : RGBA → RGB (alpha ignoré). Sinon erreur.

### 4.3 Primitives de `core/image.ts` à reproduire exactement

**Redimensionnement bilinéaire non anti-aliasé** (`image.ts:204-263`, `resize()` par défaut, `:201`). **Ne pas utiliser** `image::imageops::resize` (Triangle/CatmullRom : anti-aliasé en réduction ; non équivalent) ; écrire la boucle :

```
scaleX = srcW/dstW ; scaleY = srcH/dstH
pour y in 0..dstH : sy = (y+0.5)*scaleY - 0.5 ; y1 = floor(sy) ; wy = sy - y1
    si y1 < 0 : y1 = 0, wy = 0 ; sinon si y1 >= srcH-1 : y1 = srcH-1, wy = 0
    y2 = clamp(y1+1, 0, srcH-1)          (idem en x)
  par canal : top = p[y1][x1]*(1-wx) + p[y1][x2]*wx ; bot = p[y2][x1]*(1-wx) + p[y2][x2]*wx
              out = round(clamp(top*(1-wy) + bot*wy, 0, 255))      // résultat u8
```

`round` = `Math.round` (.5 vers +inf). Calcul en f64. Le résultat reste en `u8` entre le resize et la normalisation.

**`tensor()`** (`image.ts:400-420`) : sortie `Float32Array` planaire NCHW (`tensor[c*H*W + h*W + w]`), 3 canaux. Pour le canal de sortie `c` : canal source = `bgr ? 2-c : c` ; valeur = `pixel * norm[c] - mean[c] * norm[c]` calculé en f64 puis stocké en f32 (`norm` = `stdDeviation`). **`mean[c]`/`norm[c]` sont indexés par canal de SORTIE après la permutation** : en mode `bgr`, le canal 0 du tenseur est B et reçoit `mean[0] = 0.485*255` et `norm[0] = 1/0.229/255` (comportement identique à PaddleOCR Python qui normalise une image BGR avec mean/std dans l'ordre RGB). Ne pas « corriger ».

**`padding()`** (`image.ts:351-394`) : ajoute marges `top/bottom/left/right`, couleur de fond donnée.

**`crop({x,y,width,height})`** (`:84-98`) : copie d'une sous-image ; erreur si hors limites. (Non utilisé dans l'app : les boîtes ont toujours `points`, donc `cropRotated`.)

**`cropRotated(points)`** (`image.ts:100-139`) : `points` = `[TL,TR,BR,BL]` :
- `width = max(floor(dist(p0,p1)), floor(dist(p2,p3)), 1)` ; `height = max(floor(dist(p0,p3)), floor(dist(p1,p2)), 1)`.
- Homographie `getPerspectiveTransform` (`image.ts:690-753`) rect destination `[(0,0),(width,0),(width,height),(0,height)]` → `points` (système 8×8, élimination de Gauss-Jordan avec pivot partiel, erreur si pivot < `Number.EPSILON`). Les coins destination utilisent `width`/`height` (et non `width-1`/`height-1`).
- Pour chaque pixel destination entier `(x,y)` (sans décalage +0.5) : source = `transformPoint` (`:755-768`, dénominateur `|d| < EPSILON` → `(0,0)`) ; échantillonnage **bicubique** (`sampleCubicPixel`, `:643-663`) : `baseX=floor(x)`, `baseY=floor(y)`, taps `-1..+2`, coordonnées clampées à l'image (bord répliqué), poids `cubicCoefficients(frac)` avec `a = -0.75` (`:770-779`), sortie `round(clamp(v,0,255))`.
  ```
  c0 = ((a*x1 - 5a)*x1 + 8a)*x1 - 4a      avec x1 = t+1
  c1 = ((a+2)*t - (a+3))*t*t + 1
  c2 = ((a+2)*x2 - (a+3))*x2*x2 + 1       avec x2 = 1-t
  c3 = 1 - c0 - c1 - c2
  ```
- Si `height/width >= 1.5` : `rotateCounterClockwise()` (`:625-641`) : image `W'=height, H'=width`, `dst(x,y) = src(width-1-y, x)` (texte vertical remis à l'horizontale).

**`rotate180`** (`:141-154`) : non utilisé (pas de classifieur d'orientation).

### 4.4 Détection (DB)

Entrée du service : `Image` RGB du crop ROI. `DetectionService.run` : prétraitement → inférence → post-traitement.

**Dimensions** (`calculateDetectionResizeDimensions`, `text-detection/preprocess.ts:54-127` numérotation réelle du fichier) :
1. `resizeSource` : si `srcW + srcH < 64` → `(max(32,srcW), max(32,srcH))`, sinon `(srcW, srcH)` (`:59-60`). L'image est alors complétée à droite/en bas par du noir `[0,0,0]` (`preprocessDetection`, `preprocess.ts:23-52`, remplissage aux lignes 28-36).
2. `shortSide = min`, `longSide = max` de `resizeSource` ; `ratio` selon `limitType` (`:87-102`) : `max` → `longSide > 960 ? 960/longSide : 1` (le ratio n'agrandit jamais ; seul l'arrondi au multiple de 32 peut agrandir légèrement, ex. 342×77 → 352×64 : largeur ×1,029) ; `min` → `shortSide < L ? L/shortSide : 1` ; `resize_long` → `L/longSide`.
3. `dstW = round(rsW*ratio)`, `dstH = round(rsH*ratio)` (`:104-105`). Si `max(dstW,dstH) > 4000` : redimensionnement proportionnel à 4000 (`:106-111`).
4. **Multiples de 32** (`:114-115`) : `if dst % 32 != 0 : dst = max(round(dst/32)*32, 32)` (arrondi au plus proche, minimum 32 ; ce n'est pas un `ceil`).
5. `scaleWidth = dstW / resizeSourceW`, `scaleHeight = dstH / resizeSourceH`.

`resizedImage = inputImage.resize({width: dstW, height: dstH})` (bilinéaire §4.3) puis `tensor(mean, norm, bgr)` (`preprocess.ts:38-46`). Forme du tenseur d'entrée : `[1, 3, dstH, dstW]` float32, nom d'entrée `session.inputNames[0] ?? "x"` = `x` (`core/onnx.ts:9-14`, `service.ts:132-140`).

**Inférence et sortie** (`text-detection/service.ts:128-151`, validations `:172-197`) : sortie `session.outputNames[0]` = `fetch_name_0`. Doit être `Float32Array`, `dims.length == 4`, `batch == 1`, `H == dstH`, `W == dstW`, `channels >= 1`, `len == 1*C*H*W`. Seul le **premier canal** est utilisé (`detection.slice(0, W*H)`, `postprocess.ts:167-175`).

**Post-traitement** (`text-detection/postprocess.ts`) :
1. **Bitmap** : `bitmap[i] = scoreMap[i] > 0.3 ? 255 : 0` (comparaison stricte, `:177-183`). Pas de dilatation (`dilationKernelSize 0`, `:25-31`).
2. **`findContours`** (`core/geometry/contours.ts:13-82`), **ce n'est pas OpenCV** :
   - Balayage ligne par ligne ; pour chaque pixel actif non visité : BFS en **8-connexité**, ordre de voisinage `(-1,0),(1,0),(0,-1),(0,1),(-1,-1),(1,-1),(-1,1),(1,1)` (`:44-53`) ; on collecte `points` (ordre BFS) et `boundary` (pixels dont un voisin 4-connexe est hors image ou éteint, `:183-206`).
   - Composante retenue si `points.len() >= 20` (`minimumAreaThreshold`) **et** `boundary.len() >= 3` (`:68`).
   - **Tracé des contours** (`traceComponentBoundaries`, `:214-297`) : pour chaque pixel de la composante (ordre BFS), arêtes orientées sur ses côtés dont le voisin 4-connexe n'est pas actif : haut `(x,y)→(x+1,y)`, droite `(x+1,y)→(x+1,y+1)`, bas `(x+1,y+1)→(x,y+1)`, gauche `(x,y+1)→(x,y)` (`:242-262`). Stockées dans une map `sommet-départ → [arêtes]` (ordre d'insertion). On parcourt la map dans l'ordre d'insertion ; pour chaque arête non visitée, on suit `current.end` en prenant la **première** arête non visitée partant de ce sommet, on empile `current.start`, et on s'arrête quand l'arête suivante repart du sommet de départ (`loop.length > 1`, `:275-297`). Boucle gardée si `>= 3` sommets. Si aucune boucle : repli sur la liste des pixels (`:239`).
   - **Chaque boucle** (contour extérieur **et trous**) devient un candidat `{points: sommets-de-coins-de-pixels, area}`. Les points sont des sommets de la grille de coins (pas de simplification : un rectangle de 10×3 px donne 26 sommets alignés). Ordre final des candidats : composantes dans l'ordre de balayage, puis boucles dans l'ordre de la map.
   - Un candidat « trou » est traité comme les autres (sa moyenne de score sera typiquement < 0.6 et il sera rejeté) ; le reproduire fidèlement ou, à défaut, ne garder que les boucles extérieures et valider sur les fixtures.
3. `contours.slice(0, maxCandidates = 1000)` : troncature **dans cet ordre**, pas par aire (`text-detection/postprocess.ts:37`).
4. Pour chaque candidat (`postprocessQuadContour`, `:76-105`) :
   1. `miniBox = getMiniBox(contour.points)` ; `null` → rejet ; `shortSide < 3` (`DB_MIN_SIZE`, `:7`) → rejet.
   2. `score = boxScoreFast(scoreMap, dstW, dstH, miniBox.points)` (`scoreMode "slow"` passerait `contour.points` mais appelle la même fonction ; non utilisé). `score < 0.6` → rejet (`:90-94`).
   3. `unclipped = unclipPolygon(miniBox.points, 1.5)` ; `unclippedMiniBox = getMiniBox(unclipped)` ; `null` ou `shortSide < DB_MIN_SIZE + 2 = 5` → rejet (`:96-100`).
   4. Coordonnées d'origine : `x / scaleWidth`, `y / scaleHeight` (`:306-314`) ; `orderPointsClockwise` ; `pointsToBox(points, srcWidth, srcHeight)`.
5. **`getMiniBox`** (`:185-246`) = rectangle d'aire minimale (calipers tournants brute-force) : enveloppe convexe monotone-chain (`convexHull` `:248-285` : tri par `x` puis `y`, doublons supprimés, pop tant que `cross <= 0`, `lower` puis `upper`) ; pour chaque arête `i → i+1` de l'enveloppe : `angle = atan2(dy,dx)`, rotation de tous les points de `-angle` (`x' = x cos(-a) - y sin(-a)`, `y' = x sin(-a) + y cos(-a)`), `w = maxX-minX`, `h = maxY-minY`, `area = w*h` ; garde le premier rectangle d'aire strictement minimale (`if (area >= bestArea) continue`) ; coins `(minX,minY),(maxX,minY),(maxX,maxY),(minX,maxY)` ré-tournés de `+angle` (`rotatePoint` `:287-294`) puis `orderPointsClockwise` ; `shortSide = min(w,h)`. Retourne `null` si moins de 3 points ou enveloppe < 3.
6. **`orderPointsClockwise`** (`:323-335`) : exactement 4 points ; tri stable par `x` → `[leftA,leftB,rightA,rightB]` ; `TL = leftB.y > leftA.y ? leftA : leftB`, `BL` l'autre ; `TR = rightB.y > rightA.y ? rightA : rightB`, `BR` l'autre ; retourne `[TL, TR, BR, BL]`.
7. **`boxScoreFast`** (`:137-165`) : `minX = max(0, floor(min x))`, `maxX = min(W-1, ceil(max x))` (idem y) sur les points (flottants) ; polygone local = `trunc(p - (minX,minY))` ; pour tout pixel `(x,y)` de la boîte englobante (bornes incluses) : `isPointInPolygonInclusive({x-minX, y-minY}, polygonLocal)` (parité paire-impaire, point sur un segment = dedans, tolérance `1e-6`, `:412-447`) → somme/compte de `scoreMap[y*W+x]` ; score = somme/compte, `0` si aucun pixel.
8. **`unclipPolygon`** (`:296-304`) : `area = |shoelace|`, `perimeter` ; `area <= 0 || perimeter <= 0` → inchangé ; `distance = area * unclipRatio / perimeter` ; `offsetClosedPolygonRound(points, distance)` (port de Clipper2, jointure ronde, `core/geometry/clipper-offset.ts:38-74`) :
   - retire le point de fermeture dupliqué ; `< 3` points ou distance non finie → inchangé ; **`|distance| < 0.5` → inchangé** ; aire nulle (`<= 1e-12`) → `[]`.
   - `groupDelta = area < 0 ? -distance : distance` (aire signée `Σ(x_i*y_{i+1} - x_{i+1}*y_i)/2`, `clipper-offset.ts:274-282`) ; pour `[TL,TR,BR,BL]` en coordonnées image (y vers le bas) l'aire est positive.
   - `normals[i] = (dy, -dx)/len` de `path[i]` vers `path[i+1]` (nul si `len <= 1e-12`).
   - `arcTolerance = |delta| * 0.002` (`CLIPPER_ARC_TOLERANCE_RATIO`) ; `stepsPer360 = min(PI / acos(1 - arcTol/|delta|), |delta| * PI)` ; `stepSin = sin(2PI/stepsPer360) * (delta < 0 ? -1 : 1)` ; `stepCos = cos(2PI/stepsPer360)` ; `stepsPerRad = stepsPer360/(2PI)`.
   - Pour chaque sommet `j` (avec `k` = précédent) : si `path[j] == path[k]` → ignorer ; `sinA = cross(n[j], n[k])` où `cross(a,b) = a.y*b.x - b.y*a.x`, `cosA = dot(n[j], n[k])`, `sinA` clampé [-1,1] ; si `cosA > -0.999 && sinA*delta < 0` → un seul point : intersection `lineIntersection(P(k,n[k]), P(j,n[k]), P(j,n[j]), P(next,n[j]))` avec `P(pt,n)=pt+n*delta` (repli : `P(j,n[j])`) ; sinon arc (`doRound`, `clipper-offset.ts:126-155`) : point de départ `path[j] + n[k]*delta`, puis `ceil(stepsPerRad*|atan2(sinA,cosA)|) - 1` points obtenus en tournant l'offset de `(stepCos, stepSin)` (`x' = x*cos - sin*y`, `y' = x*sin + y*cos`), puis point final `path[j] + n[j]*delta`.
   - **Chaque point émis est arrondi à l'entier** (`Math.round`, `clipper-offset.ts:181-186`), puis `dedupeAdjacent` (supprime les doublons consécutifs et le dernier s'il égale le premier) et `trimCollinear` (retire un point situé sur le segment de ses voisins, tolérance `1e-9`, `clipper-offset.ts:215-243`).
9. **`pointsToBox`** (`:337-366`) : chaque point → `clipDetectionPoint` = `round` puis clamp à `[0, W-1]`/`[0, H-1]` (avec `W,H` = taille **d'origine** du crop, `:396-403`) ; `hasOfficialQuadSize` : `trunc(hypot(p0-p1)) > 3` **et** `trunc(hypot(p0-p3)) > 3` sinon rejet (`:368-372`) ; `minX = floor(min x)`, `maxX = ceil(max x)` (idem y) ; `width = min(W - minX, maxX - minX)`, `height = min(H - minY, maxY - minY)` ; `<= 0` → rejet. Résultat `{x: minX, y: minY, width, height, points: [TL,TR,BR,BL]}`.

Le résultat de la détection n'est pas trié ; l'ordre de lecture est calculé à la reconnaissance.

### 4.5 Reconnaissance (CRNN/SVTR, CTC)

`RecognitionService.run` (`text-recognition/service.ts:66-125`) :

1. `validBoxes = detection.filter(width > 0 && height > 0)` puis `sortBoxesByReadingOrder` (`:304-349`) :
   - Clé = `box.points[0]` (TL). Tri stable par `y` puis `x`.
   - Passe de correction : `for i in 0..n-1 { for j in (0..=i).rev() { cur=b[j], nxt=b[j+1] ; si |nxt.y - cur.y| < sameLineThreshold && nxt.x < cur.x : swap, continue ; sinon break } }` avec `sameLineThreshold = sameLinePixelThreshold = 10` px (`:355-365`, `sameLineThresholdRatio` non défini) ; comparaison stricte `<`.
2. **`maxWhRatio`** (`:242-273`) : initial `imageWidth/imageHeight = 320/48 = 6.666...` ; pour chaque boîte : `cropW = max(dist(p0,p1), dist(p2,p3), 1)`, `cropH = max(dist(p0,p3), dist(p1,p2), 1)` (flottants **sans floor**) ; ratio = `cropH/cropW >= 1.5 ? cropH/cropW : cropW/cropH` ; `maxWhRatio = max(...)`. Un **seul** `maxWhRatio` par frame (toutes boîtes confondues).
3. Les boîtes sont traitées **une par une** (batch = 1, séquentiel, `for ... await`, `:91-116`). Pas de batching.
4. `processBox` (`:148-208`) :
   - `crop = image.cropRotated(box.points)` (§4.3, éventuellement tournée CCW). Pas de classifieur 0/180° (aucun `textlineOrientationClassifier`).
   - `fixedInputWidth = getFixedInputShape(session).width` = 4ᵉ dimension de `inputMetadata[0].shape` si c'est un nombre > 0 ; **indéfini** pour ces modèles (largeur dynamique) ; en Rust, lire la forme d'entrée et n'utiliser la largeur que si elle est un entier positif.
   - `proportionalWidth = ceil(48 * crop.width / crop.height)` (dimensions du crop **après** rotation éventuelle).
   - `targetWidth = fixedInputWidth ?? max(320, proportionalWidth, ceil(48 * maxWhRatio))`.
   - `resizedWidth = min(proportionalWidth, targetWidth)` (= `proportionalWidth` en pratique, car `targetWidth >= proportionalWidth` sauf largeur fixe).
   - `crop.resize({width: resizedWidth, height: 48})` : bilinéaire §4.3 (pas de limite supérieure de largeur) ; `tensor(mean 127.5, norm 1/127.5, bgr)` ⇒ `v = p/127.5 - 1` sur le canal source `2-c`.
   - **Padding à droite par zéros dans l'espace normalisé** (`padRecognitionTensor`, `:279-299`) : tenseur final `[1, 3, 48, targetWidth]`, zone au-delà de `resizedWidth` = `0.0` sur les 3 canaux (≠ -1.0). Toutes les boîtes d'une frame sont donc remplies jusqu'à la même largeur cible dictée par la boîte la plus large.
   - Entrée `x`. Sortie : `selectOutputTensor` (`:394-426`) : parmi les sorties, la dernière dont `data` est `Float32Array`, `dims.length == 3`, `dims[0] ∈ {1,-1}`, `dims[1] > 0`, `dims[2] > 1` ; sinon erreur. Forme attendue `[1, T, C]`.
5. **Décodage CTC** (`ctcLabelDecode`, `:428-490`) :
   ```
   dict = charactersDictionary
   includesBlank = dict[0] == "" || dict[0] == "blank"      // faux pour le dict app
   required = includesBlank ? C : C - 1 ; si dict.len < required -> erreur "too small for model output classes"
   lastIndex = -1 ; text = "" ; scores = []
   pour t in 0..T :
       (maxScore, maxIdx) = argmax_i logits[t*C + i]          // premier maximum en cas d'égalité (comparaison stricte >)
       si maxIdx == lastIndex : continue
       lastIndex = maxIdx
       si maxIdx == 0 : continue                               // blank (lastIndex est mis à jour AVANT ce test)
       char = dict[includesBlank ? maxIdx : maxIdx - 1] || ""
       text += char ; scores.push(maxScore)
   confidence = scores.len > 0 ? sum(scores)/scores.len : 0
   ```
   - Blank = indice 0 ; dictionnaire sans blank, index décalé de 1 ; la dernière classe = `' '` (ajouté par l'app) ; aucune probabilité n'est recalculée (la sortie est déjà softmax).
   - `text` n'est jamais trimé ; un `' '` émis reste dans le texte. `charWhiteList` non utilisé ; `reverseText` faux.
   - `RecognitionResult = {text, box, confidence, textlineOrientation: undefined}` ; ajouté à la liste pour toutes les boîtes (même `text == ""` et `confidence == 0`).

### 4.6 Pipeline `recognize`

`PaddleOcrService.recognize(input)` (`pipelines/ocr.ts:229-285`) : `normalizeInputToRgb` ; (padding `0` ignoré) ; `detectionService.run` ; `recognitionService.run(image, boxes, options)` ; retourne `RecognitionResult[]` (déjà en ordre de lecture).

### 4.7 `processRecognition` (`pipelines/ocr.ts:291-353`)

```
filtered = results.filter(r => r.confidence >= 0.5)          // inclusif
si vide -> { text: "", lines: [], confidence: 0 }
confidence_globale = mean(filtered.confidence)               // non exposée par l'app
line = [filtered[0]] ; fullText = filtered[0].text ; avgH = filtered[0].box.height
pour i in 1..n :
    gap = |cur.box.y - prev.box.y|                           // prev = filtered[i-1] (pas le dernier de la ligne)
    thr = avgH * 0.5                                         // lineMergeThresholdRatio
    si gap <= thr :  line.push(cur) ; fullText += " " + cur.text ; avgH = moyenne des box.height de la ligne
    sinon          :  lines.push(line) ; fullText += "\n" + cur.text ; line = [cur] ; avgH = cur.box.height
lines.push(line) ; text = fullText
```

`box.y` et `box.height` sont ceux de la boîte englobante entière du §4.4. L'app n'utilise que `lines.flat()` et `text`.

### 4.8 Deltas `paddleocr@1.2.1` (installé aujourd'hui par `^1.2.0`)

Aucun changement de comportement pour la configuration de l'app (diff intégral de `src/` relu : tri de lecture, `maxWhRatio`, rembourrage, décodage CTC, détection inchangés). L'app exécute `dist/index.cjs` ; `dist` n'a pas été relu en entier, seulement recoupé par échantillons (`0.002 * polygonPerimeter`, `a = -0.75`, `sameLinePixelThreshold: 10`, `maxWhRatio`, test `maxScoreIndex === lastIndex`, seuils par défaut) :
- Reco refactorée en `text-recognition/options.ts` / `preprocess.ts` / `postprocess.ts` (même formules : `preprocess.ts:4-29`, décodage `postprocess.ts:38-91`).
- `prepareDictionary` (`postprocess.ts:16-35`) : si `useSpaceChar` (vrai via le preset v5), le dictionnaire fourni a `requiredLength - 1` entrées et ne finit pas par `' '`, un `' '` est **ajouté automatiquement**. Avec le dictionnaire de l'app (déjà complété, `len == C-1`) rien n'est ajouté ; le comportement est identique. En Rust : n'ajouter l'espace qu'une fois (soit à la lecture du yml, soit à la validation).
- Ajout de `parseRecognitionDictionary(text)` : `split(/\r?\n/)` puis retire seulement un dernier élément vide. (Attention : sur un `dict.txt` finissant par `\n ` cela garde bien la ligne `' '`.)
- Cycle de vie sérialisé (`core/session-resources.ts`) : `destroy()` libère les deux sessions via `Promise.allSettled` puis lève un `AggregateError` si une libération échoue ; `initialize()` relâche les sessions déjà créées en cas d'échec et **relance l'erreur d'origine** (`rollback`, `session-resources.ts:38-46`) : le mappage `OCR_MODEL_CORRUPT` de l'app reste valable.
- `results.push(result)` toujours (plus de cas `null`).

---

## 5. Pipeline Rust : traduction recommandée

| Étape | Implémentation |
|---|---|
| Frame → RGB8 + crop | `cropRect` (f64) puis `image::RgbImage` ; pas de permutation de canaux ; alpha ignoré |
| Détection | Resize bilinéaire maison u8 (§4.3), normalisation (f64 → f32) NCHW en **ordre BGR** avec mean/facteurs par indice de canal de sortie, `Session::run` avec entrée `x` ; sortie `fetch_name_0`, 1ᵉʳ canal |
| Post-traitement DB | Reproduire §4.4 (composantes 8-connexes + boucles d'arêtes, mini-box, score, unclip Clipper-offset arrondi, mise à l'échelle) ; `imageproc::find_contours` n'a pas la même sémantique (contours de pixels, pas de coins) ; à comparer sur fixtures |
| Crop reco | Perspective + bicubique a=-0.75 maison (§4.3) ; `imageproc::geometric_transformations::warp` n'est pas équivalent (bicubique non natif, convention de coins) |
| Reco | batch 1, hauteur 48, largeur `ceil(48*w/h)`, padding zéro à la largeur commune de la frame, normalisation `p/127.5 - 1` BGR |
| Décodage | argmax par pas de temps, collapse, blank 0, moyenne des probas |
| Regroupement | filtre ≥0.5, lignes §4.7 |
| Sessions | une paire (det, rec) par clé de reco ; file série (thread dédié + canal) ; `epoch` pour invalider ; destruction après la frame en cours |
| Modèles | `ModelStore` : sources dans l'ordre mirror/HF/tar, `.tmp` + rename, plancher 0.9×, dict.txt écrit avant l'onnx |
| Erreurs | enum avec les 6 codes §2.4 |

Pièges résumés :
- Resize non anti-aliasé (ne pas utiliser `FilterType::Triangle` de `image`).
- `mean`/`std` indexés par canal de sortie après permutation BGR.
- Détection : le ratio n'agrandit jamais (`limitType max`) mais l'arrondi au plus proche multiple de 32 peut agrandir un peu ; `scale = dst / resizeSource` (pas `dst / src`).
- Arrondis : JS `Math.round` = `floor(v + 0.5)` (arrondit les .5 négatifs vers +inf), différent de `f64::round` pour les négatifs ; les points de l'unclip peuvent être négatifs avant le clamp. Utiliser un helper unique `floor(v + 0.5)` partout.
- `cropRect` en f64 ; `floor` sur l'origine, `round` sur la taille ; `??` conserve un `0`.
- Reco : une frame = un `maxWhRatio` ; zéro-padding à droite dans l'espace normalisé.
- Asserter `len(dict)+1 == C` (837/838, 851/852, 11946/11947, 525/526, 18384/18385).
- Entrées du yml à traiter comme chaînes (`'0'`, `''''`), parseur YAML complet (alias).
- `dict.txt` : conserver la dernière ligne `' '` (pas de `trim`).
- Les contours tracent aussi les **trous** ; l'ordre des candidats dépend du balayage et de l'ordre d'insertion de la map.
- L'inférence peut légèrement différer (ORT 1.30 JS vs `ort` Rust, noyaux CPU) : prévoir une tolérance sur les probabilités dans les tests numériques ; valeur à déterminer par mesure (aucune comparaison numérique n'a été faite).

---

## 6. Cas de test à reproduire

### 6.1 Tests unitaires sans modèles (déterministes)

**`test/ocr/frame.test.js`** (`SIZES = [[1366,768],[1366,705],[1858,1046],[1002,601],[1920,1080],[3840,2160],[7,5]]`, `frame.test.js:11`)

1. `crop rectangles always lie inside the frame...` (`:19`) : pour chaque taille × chaque ROI (`map name` `{0,0.65,0.85,0.30}`, `endgame` `{0.75,0.9,1-0.75,1-0.9}`, `endgame (implicit size)` `{x:0.75,y:0.9}`, `lobby` `{0.85,0,1-0.85,0.45}`) : `left>=0`, `top>=0`, `width>=1`, `height>=1`, `left+width<=W`, `top+height<=H`.
2. `1366x768 endgame corner` (`:32`) : `cropRect(1366,768,ENDGAME_ROI) == {left:1024, top:691, width:342, height:77}`.
3. `sharp accepts every crop, from encoded and raw frames alike` (`:36`) : buffer gris 128 RGBA brut et PNG équivalent ; pour chaque (taille, ROI) : sortie `width/height == cropRect(...)`, `data.len() == w*h*3` (RGB, alpha retiré), pour les deux types d'entrée.

Valeurs attendues de `cropRect` (calculées avec l'arithmétique f64 de l'upstream ; à intégrer comme tests dorés) :

| Taille | map name | endgame (explicite et implicite) | lobby |
|---|---|---|---|
| 1366×768 | l0 t499 w1161 h230 | l1024 t691 w342 h77 | l1161 t0 w205 h346 |
| 1366×705 | l0 t458 w1161 h212 | l1024 t634 w342 h70 | l1161 t0 w205 h317 |
| 1858×1046 | l0 t679 w1579 h314 | l1393 t941 w465 h105 | l1579 t0 w279 h471 |
| 1002×601 | l0 t390 w852 h180 | l751 t540 w251 h60 | l851 t0 w150 h270 |
| 1920×1080 | l0 t702 w1632 h324 | l1440 t972 w480 h108 | l1632 t0 w288 h486 |
| 3840×2160 | l0 t1404 w3264 h648 | l2880 t1944 w960 h216 | l3264 t0 w576 h972 |
| 7×5 | l0 t3 w6 h2 | l5 t4 w2 h1 | l5 t0 w1 h2 |
| 7680×4320 | l0 t2808 w6528 h1296 | l5760 t3888 w1920 h432 | l6528 t0 w1152 h1944 |

**`test/ocr/model-catalog.test.js`**

4. `maps the tesseract language codes...` (`:13`) : `eng`,`por` → `['latin']` ; `rus` → `['cyrillic']` ; `kor` → `['korean']` ; `tha` → `['thai']` ; `jpn`,`chi_tra` → `['default']`.
5. `falls back to every script group...` (`:24`) : `'all'`, `''`, `'klingon'` → `FALLBACK_ORDER` ; `FALLBACK_ORDER[0] == 'latin'`.
6. `reports which languages...` (`:31`) : `eng deu fra spa ita por pol tur rus kor tha jpn chi_sim chi_tra` supportés ; `'all'` non.
7. `every script group resolves to the shared detection model plus its own recognition model` (`:38`) : pour chaque clé : `[DETECTION_MODEL, RECOGNITION_MODELS[key]]` ; `url` se termine par `.tar`.
8. `rejects an unknown script group` (`:47`) : `assetsForRecognitionKey('martian')` → erreur `/Unknown recognition model key/`.
9. `tries HuggingFace before the official archive` (`:51`) : pour `latin` : `sources[0].kind == 'files'`, `base` = `https://huggingface.co/PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx/resolve/main`, `dictionaryFormat == 'yml'`, dernière source `kind == 'tar'` avec `url == asset.url`.
10. `a configured mirror is tried before any remote source` (`:66`) : `OCR_MODEL_MIRROR='https://example.test/ocr-models/'` → `sources[0].base == 'https://example.test/ocr-models/latin_PP-OCRv5_mobile_rec'`, `dictionaryFormat == 'txt'`, `sources[1].kind == 'files'` et `base` contient `huggingface.co`.
11. `assets say whether they need a dictionary...` (`:81`) : `DETECTION_MODEL.kind == 'detection'` ; tous les `RECOGNITION_MODELS[*].kind == 'recognition'` ; `attempts` HF (2) `<` `attempts` tar (3).

**`test/ocr/model-store.test.js`** (serveur HTTP local ; sources injectées ; archive ustar synthétique avec `tiny_rec/inference.onnx` (45 octets), `tiny_rec/inference.yml` (`character_dict: [a,b,c]`), une entrée `tiny_rec/PaxHeader/ignored` de type `x`, puis 1024 octets nuls)

12. `extracts the inference files and skips tar metadata entries` (`:35`) : clés `['tiny_rec/inference.onnx','tiny_rec/inference.yml']` ; longueur de l'onnx = longueur source.
13. `reads the CTC dictionary ... trailing space class` (`:41`) : `['a','b','c',' ']`.
14. `detection archives carry no dictionary` (`:47`) : yml sans `PostProcess` → `null`.
15. `rejects a malformed dictionary` (`:52`) : `character_dict: {a: 'b'}` → erreur `/malformed PostProcess.character_dict/`.
16. `defaultModelsDir honours OCR_MODELS_DIR` (`:57`) : `/tmp/some-models`.
17. `ensure() downloads, unpacks and caches...` (`:93`) : `has` faux avant ; `ensure` avec progression (`progress.at(-1).modelId == 'tiny_rec'`, `progress.len() > 0`) ; `has` vrai ; dictionnaire `['a','b','c',' ']` ; `modelPath == <dir>/tiny_rec/inference.onnx` ; aucun `inference.onnx.tmp` restant ; second `ensure` : **1 seule** requête serveur au total.
18. `a truncated download is rejected and the next source is tried` (`:121`) : 1ʳᵉ source renvoie 5 octets pour un `bytes` attendu de 45 (plancher 40) → rejet ; repli sur le tar ; la requête `/tiny_rec.tar` est observée ; fichier final = 45 octets.
19. `a recognition model without its dictionary is a failed source` (`:145`) : source `files` avec `dict.txt` en 404 → `ensure` rejette avec `code == 'OCR_MODEL_DOWNLOAD_FAILED'` et message `/without its dictionary/` ; `has == false` ; pas d'`inference.onnx` sur disque.
20. `a detection model needs no dictionary` (`:164`) : `kind:'detection'`, `dict.txt` en 404 → OK, `dictionary == null`, `has == true`.
21. `a mirror dict.txt with Windows line endings is split cleanly` (`:183`) : `'a\r\nb\r\nc\r\n '` → `['a','b','c',' ']` (le dernier élément est l'espace ; aucun `\r` résiduel).
22. `a truncated or dictionary-less model already on disk counts as missing` (`:204`) : asset `{bytes:1000, kind:'recognition'}` ; onnx de 500 octets + dict → `has == false` ; onnx de 1000 → `true` ; sans `dict.txt` → `false` ; `remove` supprime le dossier.

**`test/ocr/ocr-engine.test.js`** (faux services injectés via `createService`, pixels `{1x1, 3 octets}`)

23. `dispose() destroys the sessions` (`:22`) : après `recognize`, `dispose`, `whenIdle` : `services[0].destroyed == true` ; un nouveau `recognize` crée un 2ᵉ service non détruit.
24. `dispose() waits for the frame being read` (`:40`) : journal exact `['s:recognize:start','s:recognize:end','s:destroy']` (inférence de 50 ms en cours pendant `dispose`).
25. `dispose() does not wait for a model still downloading` (`:52`) : `dispose` retourne en `< 50 ms` pendant un `prepare` en attente ; une fois la création résolue, le service est détruit.
26. `frames queued before dispose() are dropped` (`:70`) : 2 frames en file, `dispose` pendant la 1ʳᵉ ; la 2ᵉ est rejetée avec `code == 'OCR_DISPOSED'` ; un seul service créé au total.
27. `a failed session load is not cached` (`:85`) : 1ʳᵉ création jette `OCR_MODEL_DOWNLOAD_FAILED` ; `prepare` rejette avec ce code ; second `prepare` réussit ; 2 appels de création.

### 6.2 Tests d'intégration (nécessitent les modèles ; sautés sinon)

`test/helpers/ocr.js` : langue des fixtures `eng` ; dossier = `defaultModelsDir()` ; `missingModelsReason()` vérifie `store.has(asset)` pour détection + reco `latin`. Fixtures : `test/fixtures/map-detector/*.png` ; `map-name-crop-forgotten-ruins.png` et `map-name-crop-freddy-fazbears-pizza.png` = **1728×648** (RGB 8 bits) ; `endgame-public-scoreboard.png` = **7680×4320** (RGBA, le commentaire du test dit « 4K » mais la fixture est en 8K).

28. `reads a map-name crop` (`ocr-service.test.js:18`) : `forgotten-ruins` sans ROI → `items.length >= 2` ; `text` match `/FORGOTTEN\s*RUINS/i` ; pour chaque item `typeof text == 'string'` et `0.5 < confidence <= 1`.
29. `crops a fractional ROI` (`:29`) : `endgame-public-scoreboard.png` + ROI `{x:0.75,y:0.9}` → textes `['CONTINUE']` (trim + majuscules) ; `forgotten-ruins` + ROI `{x:0,y:0,width:0.1,height:0.2}` → 0 item.
30. `keeps working after dispose()` (`:45`) : `freddy-fazbears-pizza` donne `items > 0` ; `dispose` ; la lecture suivante donne encore `items > 0` et `text` match `/FREDDY\s*FAZBEAR/i`.
31. `serves concurrent calls without interleaving` (`:59`) : 3 appels simultanés [ruins, freddy, ruins] → textes `/FORGOTTEN\s*RUINS/i`, `/FREDDY\s*FAZBEAR/i`, `/FORGOTTEN\s*RUINS/i`, dans cet ordre.
32. `runs inference off the calling thread and matches the in-process engine` (`:72`) : mode worker et mode in-process donnent le même `text` et les mêmes `items[].text`. (Rust : mêmes résultats via thread dédié et appel direct.)
33. `a crashed worker fails its pending call with OCR_WORKER_FAILED` (`:87`) : on tue le worker pendant un appel → rejet `code == 'OCR_WORKER_FAILED'` ; l'appel suivant fonctionne (nouveau worker) et lit `/FORGOTTEN\s*RUINS/i`.

### 6.3 Tests supplémentaires recommandés (sans modèles, dérivés des formules)

Dimensions d'entrée de la détection (`limitType max`, 960, multiples de 32 ; calculées à la main avec la logique de `calculateDetectionResizeDimensions`, **non exécutées** sur le JS) :

| Crop (W×H) | resizeSource | dst (W×H) | scaleW, scaleH |
|---|---|---|---|
| 1728×648 (fixtures map-name) | 1728×648 | 960×352 | 0.5556, 352/648 |
| 1632×324 (ROI map-name d'un 1920×1080) | 1632×324 | 960×192 | 0.5882, 0.5926 |
| 1920×432 | 1920×432 | 960×224 | 0.5, 0.5185 |
| 342×77 (ROI endgame d'un 1366×768) | 342×77 | 352×64 | 1.0292, 0.8312 |
| 480×324 | 480×324 | 480×320 | 1.0, 0.9877 |
| 7×5 (somme < 64) | 32×32 (noir à droite/bas) | 32×32 | 1.0, 1.0 |
| 1000×100 | 1000×100 | 960×96 | 0.96, 0.96 |

Reco : pour un crop de `w×h` : `proportionalWidth = ceil(48*w/h)` ; `targetWidth = max(320, proportionalWidth, ceil(48*maxWhRatio))`.
CTC : sorties synthétiques `[1,T,C]` avec séquence `blank,a,a,blank,a,b` → texte `aab` ; dictionnaire sans espace final de longueur `C-2` → erreur de longueur ; confiance = moyenne des maxima émis (0 si rien émis).
`processRecognition` (trois cas indépendants) : (a) deux items de confiance 0.49 et 0.5 → seul le second est conservé ; (b) deux boîtes `{y:10,h:20}` puis `{y:19}` → même ligne (`|19-10| = 9 <= 20*0.5`), jointes par un espace ; (c) deux boîtes `{y:10,h:20}` puis `{y:25}` → lignes distinctes (`15 > 10`), jointes par `\n`. L'écart est mesuré contre l'item **précédent** (pas contre le début de la ligne) : une chaîne `y=10, 19, 28` reste sur une seule ligne tant que chaque pas est `<= avgH*0.5`.
Parité : prévoir un harnais qui compare, sur les fixtures, les `text` (exacts) et `confidence` (tolérance à fixer par mesure, ±1e-3 comme point de départ, non mesurée) entre `npm run ocr-test` upstream et le Rust (`scripts/ocr-test.js` fournit le format de référence).

---

## 7. Options Rust (crates existants)

Niveau de preuve : métadonnées crates.io (API) + README/doc GitHub lus ; **le code de ces crates n'a pas été lu** et aucun n'a été exécuté. Aucune parité avec `paddleocr` JS n'est établie. Date de consultation : 2026-12-07.

| Crate | Version / MàJ | Runtime | Couvre PP-OCRv5 det+rec ? | Remarques |
|---|---|---|---|---|
| **`oar-ocr`** | 0.11.2 (2026-12-03, Apache-2.0, rust 1.95) | `ort =2.0.0-rc.15` (pin exact), `image ^0.25`, `imageproc ^0.27` | **Oui** : README « Text detection : PP-OCRv4, PP-OCRv5, PP-OCRv6 » ; recognition v3/v4/v5/v6 ; modèles v5 mobile det/rec + reco `latin`, `cyrillic`, `korean`, `th`, `en`, etc. listés (`docs/models.md`) ; builders `OAROCRBuilder::new(det, rec, dict)` avec **modèles et dictionnaire en mémoire** (`&[u8]`, `character_dict_content`) | Candidat n°1. Réserves : batch de reco par défaut 4 sur CPU, chaque lot **rempli à la largeur du plus large** (pas un `maxWhRatio` par frame comme `paddleocr`), la doc montre un exemple `TextDetectionConfig {score_threshold 0.3, box_threshold 0.6, unclip_ratio 1.5, max_candidates 1000}` (mêmes valeurs que v5) ; pas de preuve que prétraitement/NMS/CTC soient identiques. Format du dictionnaire (classe espace finale) à vérifier. Dépend de `ort` rc.15 (cohérent avec `ort` crate le plus récent `2.0.0-rc.15`, 2026-10-19). Crate lourd (layout, VL, candle...) : désactiver les features |
| **`paddle-ocr-rs`** | 0.6.1 (2025-08-31 ; dépôt `mg-chao`, dernier commit 2026-07-02 « support v6 ») | `ort ^2.0.0-rc.10`, `clipper-sys` + `geo-clipper` (C++), `imageproc ^0.25`, `ndarray` | Annonce PaddleOCR via ONNX Runtime ; **support PP-OCRv5 non vérifié** (README de 3 lignes) | Dépendance C++ (`clipper-sys`) : build plus lourd. Référence potentielle pour l'unclip exact (pyclipper) |
| **`pure-onnx-ocr`** | 0.3.2 (2026-10-22, Apache-2.0) | **`tract-onnx`**, pas `ort` | Annonce PP-OCRv5/v6 DBNet+CTC « sans C/C++ » | Ne répond pas à la contrainte `ort` ; inférence tract plus lente que ORT a priori (non mesuré) |
| **`ocrs`** | 0.14.0 (2026-11-08, MIT/Apache) | `rten` (moteur maison) | **Non** : modèles propres (pas PaddleOCR) | Hors sujet pour la parité |
| `paddleocr_rs` | 0.1.1 (2024-12-16) | ort | PP-OCRv4 uniquement (description) | Obsolète |

Recommandation : (a) soit écrire le pipeline maison décrit ici (≈ 600-800 lignes : resize, tenseurs, contours, mini-box, unclip, CTC, tri) avec `ort` + `image`, ce qui garantit la parité de seuils et de dictionnaires de l'app ; (b) soit adopter `oar-ocr` en désactivant ses features inutiles, **à condition** de revalider les seuils applicatifs (`CONFIDENT_MIN 0.85`, lobby 0.9, filtre 0.5) sur les fixtures, car les écarts de pré/post-traitement modifient légèrement texte et confiances. Dans les deux cas : le crate `ort` n'est pas stabilisé (2.0.0-rc.x) ; épingler la version exacte.

---

## 8. Points d'attention et divergences connues

- Aucune version du paquet n'est verrouillée en amont (pas de lockfile) : le comportement documenté vaut pour 1.2.0 et 1.2.1 (identiques pour cette configuration).
- `paddingBoxVertical/Horizontal`, `textlineOrientation`, `charWhiteList`, `dilation`, `poly` : inutilisés par l'app ; ne pas les porter.
- Le mode de score `slow` est un leurre dans le paquet (appelle `boxScoreFast`).
- `confidence` globale de `processRecognition` n'est pas consommée.
- L'app compte sur une dérive possible de lecture : HUD/perks lus dans la même zone que les rosters (AGENTS.md:121) ; `text` n'est jamais nettoyé côté moteur ; les appelants appliquent `trim()` et leurs filtres.
- Fichier parasite `:memory:.ses` créé par `onnxruntime-node` dans le CWD (artefact sans objet en Rust).
- Packaging npm (exclusions de binaires, `asarUnpack`) : sans objet en Rust (AGENTS.md:125).
- Emplacement de configuration par défaut : `%APPDATA%\dbd-map\ocr-models` ; le Rust peut choisir un autre dossier, mais garder le format `<id>/inference.onnx` + `dict.txt` si l'on veut réutiliser les modèles déjà téléchargés par l'app Electron.
