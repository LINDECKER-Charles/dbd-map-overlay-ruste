# Upstream `dbd-map-overlay` : modules « domaine pur » (spécification de portage Rust)

Source : `F:\Git\dbd-map-overlay-upstream` (HEAD upstream `8b0f9ad`, AGENTS.md du 2026-10-23). Les tests de `map-match` / `overlay-position` / `realm-catalog` passent tels quels (38 tests, `node --test`).
Toutes les valeurs de la section 9.5 et de 8.2 sont des sorties réelles du JS exécuté.

Sommaire : 0 contexte · 1 primitives · 2 canonicalisation + scoring · 3 `findClosestMapMatch` · 4 `overlay-position` · 5 realms · 6 `utils` · 7 i18n · 8 inventaire `maps/` · 9 cas de test · 10 pièges de portage.

---

## 0. Contexte d'usage

- `pathLookup` : dictionnaire **ordonné** `clé -> chemin`. Construit dans `renderer/main/services/catalog.js#load` : pour chaque chemin de `[...custom, ...photos]` (customs d'abord), `parseMapPath(path)` puis `lookup["{creator}/{realm}/{map}"] = path` où `map` **garde l'extension**. Clé sans slash initial (`SamoelColt/The Macmillan Estate/Coal Tower.png`), valeur avec (`/SamoelColt/...`). Les customs (< 3 segments) donnent `Custom/Custom/x.png`.
- **L'ordre d'insertion est sémantique** (`keys.find`, égalités de score : premier gagnant). En Rust : `IndexMap<String,String>` ou `Vec<(String,String)>`, jamais `HashMap`.
- Appelants : `catalog.findClosestMapMatch(mapKey, creatorOverride, opts)` ; `preferred = creatorOverride !== undefined ? creatorOverride : (settings.preferredCreator || '')`. Détecteur / lobby / hotkeys : `fallback` par défaut (true). Changement de créateur (galerie ou dropdown) : `{fallback:false}` avec `identity = logicalMapKeyFromPath(chemin courant)`.
- Les clés de détection OCR sont `Realm/Map` (anglais, sans extension). Une clé complète `Creator/Realm/Map[.ext]` est aussi acceptée.

---

## 1. Primitives (`map-match.js`)

### 1.1 `stripExtension(key)`
`key.replace(/\.[^.]+$/, '')` : supprime le dernier `.xxx` **en fin de chaîne entière**, sans tenir compte des `/`. `foo.bar/baz` -> `foo` ; `a/b/.hidden` -> `a/b/` ; `c.` inchangé (`[^.]+` exige ≥1 char) ; `x.tar.gz` -> `x.tar`. À reproduire tel quel.

### 1.2 `fileBaseName(key)`
`stripExtension(String(key).replace(/\\/g,'/').split('/').pop())`.

### 1.3 `foldName(s)` : étapes dans l'ordre, regex verbatim
```js
String(s || '')                       // 0. null/undefined/""/0/false -> ""
  .normalize('NFD')                   // 1. décomposition canonique
  .replace(/[\u0300-\u036f]/g, '')    // 2. retire les diacritiques combinants
  .toLowerCase()                      // 3. minuscules Unicode
  .replace(/[''`´’]/g, '')            // 4. supprime les apostrophes
  .replace(/[^a-z0-9]+/g, ' ')        // 5. toute suite hors [a-z0-9] -> UN espace
  .replace(/\s+/g, ' ')               // 6. (no-op après 5, conservé)
  .trim()                             // 7.
```
- Étape 4 : la classe contient exactement U+0027 `'` (écrit deux fois dans la source), U+0060 `` ` ``, U+00B4 `´`, U+2019 `’`. **U+2018 `‘` n'y est PAS** : il devient un espace à l'étape 5 (`l‘a` -> `l a`).
- Tout caractère non ASCII non décomposable est perdu (devient séparateur) : `ß`, `ı`, `ø`, `ł`, CJK, cyrillique, grec, ligatures (NFD, pas NFKD). `Ωmega` -> `mega` ; `日本語` -> `""` ; `ﬁ` -> `""` ; `İstanbul` -> `istanbul`.
- Sortie : uniquement `[a-z0-9 ]`, sans espaces multiples ni de bord. `levenshtein` et `\b` ne voient donc que de l'ASCII sur ses sorties.
- Rust : `unicode-normalization` (`nfd()`), filtrer `'\u{300}'..='\u{36f}'`, `to_lowercase()`, puis boucle : ASCII alnum -> garde ; `' ` ´ ’` -> saute ; autre -> séparateur unique (dédoublonné, puis trim). **Ordre 4 avant 5** : `don't` -> `dont` (pas `don t`).

### 1.4 `levenshtein(a, b)`
Distance d'édition classique (insertion/suppression/substitution coût 1), DP complète `(m+1)x(n+1)`, comparaison `a[i-1] === b[j-1]` sur unités UTF-16. Sur sorties de `foldName` (ASCII) : équivalent à `chars()`. Pas de Damerau (`ab`/`ba` = 2). Réutilisé par `ocr-matcher.js` et la recherche du catalogue (hors périmètre).

### 1.5 `parseMapPath(filePath)` -> `{creator, realm, map, base} | null`
```
parts = String(filePath||'').replace(/\\/g,'/').split('/').filter(non vide)
if parts.len == 0: return null
map  = parts.last ; base = stripExtension(map)
if parts.len >= 3: return {creator: parts[0], realm: parts[len-2], map, base}
else:              return {creator:'Custom', realm:'Custom', map, base}
```
Avec ≥4 segments : `creator` = **premier** segment, `realm` = avant-dernier. Avec 2 segments (`a/b`) -> Custom/Custom (map = `b`).

### 1.6 `logicalMapKeyFromPath(filePath)` -> `"Realm/MapSansExt" | null`
```
if !filePath: null
parts = String(filePath).replace(/\\/g,'/').split('/').filter(non vide)
if parts.len < 3: null
mapName = stripExtension(parts.last) ; realm = parts[len-2]
if !mapName || !realm: null
return realm + "/" + mapName
```

### 1.7 `splitRealmMap(mapKey)` -> `{realm, map}`
```
parts = stripExtension(String(mapKey||'').replace(/\\/g,'/')).split('/').filter(non vide)
len>=3 -> {realm: parts[len-2], map: parts[len-1]}
len==2 -> {realm: parts[0], map: parts[1]}
sinon  -> {realm:'', map: parts[0] || ''}
```
`stripExtension` s'applique à la chaîne entière **avant** le split (`dr. x/y` -> realm `''`, map `dr`).

### 1.8 `destRealmName(key)`
`parts = String(key).replace(/\\/g,'/').split('/').filter(non vide)` ; `parts.len >= 3 ? parts[len-2] : ''`.

---

## 2. Canonicalisation et scoring

### 2.1 `canonicalMapName(fileBase)`
```js
let name = String(fileBase || '').trim();
const dash = name.search(/\s+-\s+/);          // 1er " - " (>=1 espace de chaque côté)
if (dash !== -1) name = name.slice(0, dash).trim();   // coupe " - Istari" etc.
name = name.replace(/\([^)]*\)/g, ' ');       // retire TOUTES les parenthèses (étages), remplacées par espace
name = foldName(name);                        // accents, apostrophes, ponctuation, casse
name = name.replace(/\b(eu|na|\d+)\b/g, ' ').replace(/\s+/g, ' ').trim();  // mots entiers eu / na / nombres, N'IMPORTE OÙ
name = name.replace(/^the /, '');             // "the " initial, en dernier
return name;
```
- Ordre significatif : coupe au tiret **avant** `foldName` (`Coal-Tower - x` ne coupe qu'au tiret entouré d'espaces ; `Coal-Tower` -> `coal tower`).
- `\b(eu|na|\d+)\b` sur `[a-z0-9 ]` : mots `eu`, `na` ou suites de chiffres **partout** (`Apollo 11 Base` -> `apollo base`). Les chiffres romains sont **conservés** (`Macmillan Estate I` -> `macmillan estate i`).
- `the ` n'est retiré que s'il reste un espace derrière : `The` -> `the` ; `The EU` -> `the`.
- Peut renvoyer `""` (`NA`, `(only)`) : `nameScore` renvoie alors `None`.
- Les noms de **realm** passent aussi par cette fonction (`The MacMillan Estate` -> `macmillan estate` ; `Léry's`/`Lery's Memorial Institute` -> `lerys memorial institute`).

### 2.2 `cleanliness(fileBase)` (plus petit = plus propre)
```
n = len_utf16(String(fileBase||'')) / 1000
if /\([^)]*\)/.test(fileBase):    n += 2
if /\d/.test(fileBase):           n += 1
if /\b(EU|NA)\b/i.test(fileBase): n += 1
if /\s-\s/.test(fileBase):        n += 0.5
```
Regex sur texte **brut** (non plié) ; `\d`/`\b` ASCII (Rust : `[0-9]`, `(?-u:\b)`, `(?i)`). Longueur en unités UTF-16 vs `chars().count()` : identique hors BMP (aucun nom réel).

### 2.3 `firstTokenOk(a,b)`
```
ta = a.split(' ')[0] || '' ; tb = b.split(' ')[0] || ''
if !ta || !tb: false
if ta==tb || ta.startsWith(tb) || tb.startsWith(ta): true
return min(len ta, len tb) >= 6 && levenshtein(ta,tb) <= 2
```
### 2.4 `tokensInOrder(shorter, longer)`
```
a = shorter.split(' ').filter(non vide) ; b = longer.split(' ').filter(non vide)
if a.len < 2: false
i = 0
for token in b:
    if token == a[i]: i++          // a[i] hors bornes = undefined, jamais égal
    if i == a.len: return true
return false
```
Sous-séquence ordonnée de tokens ; appelée dans les deux sens (aucun tri par longueur).
### 2.5 `sharedPrefixTokens(a,b)` : nombre de tokens identiques en tête (split ' ', filter non vide).

### 2.6 `nameScore(candidateBase, targetBase)` -> `Option<f64>` (plus bas = meilleur)
```
cand = canonicalMapName(candidateBase) ; target = canonicalMapName(targetBase)
if !cand || !target: None
if cand == target: 0
if cand.startsWith(target) || target.startsWith(cand): 1
if cand.includes(target) || target.includes(cand):
    shorter = (cand.len <= target.len) ? cand : target
    tokens = shorter.split(' ').filter(non vide)
    if tokens.len >= 2 || shorter.len >= 8: return 2      // sinon on continue plus bas
if tokensInOrder(cand,target) || tokensInOrder(target,cand): 2
if sharedPrefixTokens(cand,target) >= 2: 4
if !firstTokenOk(cand,target): None
dist = levenshtein(cand,target) ; maxLen = max(cand.len, target.len)
if dist > max(2, floor(maxLen*0.25)): None
return 3 + dist
```
Scores possibles : 0, 1, 2, 4 (préfixe 2 tokens), 3+dist (dist ≥ 1 -> ≥ 4 ; égalité possible avec 4). Exemples réels : `("Coal Tower 1 - Istari","Coal Tower")`=0 ; `("Gideon Meat Plant","The Game")`=None ; `("Rancid Abbatoir","Rancid Abattoir")`=5 ; `("Badham Preeschool","Badham Preschool")`=4 ; `("Father Cambell's Chapel","Father Campbell's Chapel")`=4 ; `("Raccoon City Police Station East Wing","Raccoon City East (Lower Floor)")`=2 ; `("Raccoon City Police Station (Lower Floor)","Raccoon City Police Station East Wing")`=1 ; `("Lake Mine","Ormond Lake Mine")`=2 ; `("Midwich (Lower Floor)","Midwich Elementary School")`=1 ; `("Game","The Game Over")`=1 ; `("The Undrground Complex","The Underground Complex")`=4 ; `("Dead Sands","Dead Sand")`=1 ; `("Blood Lodge","Wreckers Yard")`=None ; `("Temple Of Purgation","The Temple of Purgation")`=0 ; `("Tricksters Delusion","Trickster's Delusion")`=0 ; `("Forgotten Ruins","Forgotten Ruins (Lower Floor)")`=0.

### 2.7 `pickBestKey(keys, pathLookup, targetName)` -> chemin | null
```
bestKey=None ; bestScore=+inf ; bestClean=+inf
for key in keys (ordre donné):
    base = fileBaseName(key)
    score = nameScore(base, targetName) ; if None: continue
    clean = cleanliness(base)
    if score < bestScore || (score == bestScore && clean < bestClean): update
return bestKey ? pathLookup[bestKey] : null
```
Comparaisons strictes : à score ET propreté égaux, le premier reste. `closestByMapName` = alias.

### 2.8 `matchByRealmSwapOrUnique(keys, pathLookup, sourceRealm, sourceMap)` -> chemin | null
`sourceRealm`/`sourceMap` arrivent en minuscules (issus de `normalizedKey`) mais tout passe par `canonicalMapName`.
```
srcRealm = canonicalMapName(sourceRealm) ; srcMap = canonicalMapName(sourceMap)
if !srcMap: null
swapped=[] ; sameRealm=[]
for key in keys:
    destRealm = canonicalMapName(destRealmName(key))      // "" si < 3 segments
    destMap   = canonicalMapName(fileBaseName(key))
    if srcRealm && destRealm == srcRealm: sameRealm.push(key)
    if destRealm == srcMap: swapped.push(key)
    else if srcRealm && destMap == srcRealm && destRealm != srcRealm: swapped.push(key)

if swapped.len == 1: return lookup[swapped[0]]            // aucune vérif de nom
if swapped.len > 1:
    namedForRealm = swapped.filter(k => canonicalMapName(fileBaseName(k)) == srcRealm)
    if namedForRealm.nonEmpty: return pickBestKey(namedForRealm, lookup, sourceRealm)   // RETURN même si null
    namedForMap = pickBestKey(swapped, lookup, sourceMap)
    if namedForMap: return namedForMap
    // sinon on continue ci-dessous

namedAfterRealm = sameRealm.filter(k => canonicalMapName(fileBaseName(k)) == srcRealm)
if namedAfterRealm.len == 1: return lookup[namedAfterRealm[0]]

if sameRealm.len == 1:
    only = sameRealm[0] ; destMap = canonicalMapName(fileBaseName(only))
    if destMap == srcRealm || destMap == srcMap: return lookup[only]
    if nameScore(fileBaseName(only), sourceMap) != None: return lookup[only]
    if srcRealm && nameScore(fileBaseName(only), sourceRealm) != None: return lookup[only]
if sameRealm.len > 1:
    canons = set(canonicalMapName(fileBaseName(k)) for k in sameRealm)
    if canons.len == 1:
        return pickBestKey(sameRealm, lookup, sourceMap)
            || lookup[ sameRealm trié (stable) par cleanliness croissante ][0]
return null
```
Le `return pickBestKey(namedForRealm,…)` retourne immédiatement, y compris `null` (pas de repli vers la suite).

---

## 3. `findClosestMapMatch(mapKey, pathLookup, preferredCreator, opts = {})` -> `string | null`

```
if !mapKey || !pathLookup: null
fallback = opts.fallback !== false                        // défaut TRUE ; seul `false` strict le coupe
normalizedKey = String(mapKey).replace(/\\/g,'/').trim().toLowerCase()
preferred     = (preferredCreator || '').trim().toLowerCase()
allKeys       = clés de pathLookup (ordre d'insertion)
{realm, map: mapName} = splitRealmMap(normalizedKey)

exactMatch(key)   = foldName(stripExtension(key)) == foldName(normalizedKey)
partialMatch(key) = foldName(key).includes(foldName(normalizedKey))      // sous-chaîne sur chaînes pliées

search(keys):
    1. exact   = keys.find(exactMatch)   -> return lookup[exact]
    2. partial = keys.find(partialMatch) -> return lookup[partial]
    3. byName  = pickBestKey(keys, lookup, mapName)  -> si non null, return
    4. return matchByRealmSwapOrUnique(keys, lookup, realm, mapName)

if preferred != '':
    inPreferred = allKeys.filter(k => k.toLowerCase().startsWith(preferred + '/'))
    hit = search(inPreferred) ; if hit: return hit
    if !fallback: return null
return search(allKeys)
```
Points exacts :
- **Ordre des stratégies** : exact -> partiel -> meilleur nom de map (`nameScore`) -> realm/map inversés ou fichier unique du realm. D'abord dans le sous-ensemble du créateur préféré ; puis, si `fallback`, dans **toutes** les clés (préféré inclus à nouveau). Sans créateur préféré : une seule passe sur `allKeys`, `fallback:false` sans effet.
- `exactMatch` : `normalizedKey` n'est **pas** dépouillée de son extension, la clé candidate l'est. L'exact ne touche donc que les clés complètes *sans* extension (`creator/realm/map`) ; avec extension (`…/coal tower.png`) l'exact échoue mais le partiel réussit. Une clé de détection `Realm/Map` n'est jamais « exact ».
- `partialMatch` : sous-chaîne de la chaîne pliée (pas de frontières de tokens) ; la clé pliée inclut créateur + realm + map + extension (`eagerface the macmillan estate coal tower png`). Dégénéré : `foldName(normalizedKey) == ""` (`"//"`, `"  "`) -> `includes("")` vrai -> **première clé** du sous-ensemble.
- Filtre créateur : `k.toLowerCase().startsWith(preferred + '/')` (pas de pliage d'accents).
- Sortie : la **valeur** de `pathLookup` (chemin avec `/` initial), jamais la clé ; `null` sinon.
- `fallback:false` : utilisé pour les swaps de layout, ne jamais substituer l'artiste d'un autre. Auto-détection : `fallback:true` -> `player.js` loggue `creator-fallback` si le créateur résolu ≠ préféré (hors matcher).

---

## 4. `overlay-position.js`

`PRESET_GLIDE = {"1":{x:0,y:0}, "2":{x:100,y:0}, "3":{x:0,y:100}, "4":{x:100,y:100}}` (1 haut-gauche, 2 haut-droite, 3 bas-gauche, 4 bas-droite).

- `presetToGlide(position)` = `PRESET_GLIDE[String(position)] || PRESET_GLIDE["1"]` (nombre ou chaîne ; tout autre -> haut-gauche).
- `clampPercent(value, fallback)` : `n = parseFloat(value)` ; `!Number.isFinite(n)` -> `fallback` ; sinon `min(100, max(0, n))`. `parseFloat` JS tolère un préfixe numérique (`"12abc"`=12, `" 5"`=5, `"1e2"`=100) ; `null`/`undefined`/`""`/`"abc"`/`NaN`/`±Infinity` -> fallback.
- `computeOverlayPosition({workArea:{x,y,width,height}, overlayWidth, overlayHeight, position, glideX, glideY})` -> `{x,y}` :
```
freeW = max(0, workArea.width  - overlayWidth)
freeH = max(0, workArea.height - overlayHeight)
preset = presetToGlide(position)
gx = clampPercent(glideX, preset.x) ; gy = clampPercent(glideY, preset.y)     // repli PAR AXE
x = workArea.x + round(gx / 100 * freeW)      // ordre flottant : (gx/100) * freeW
y = workArea.y + round(gy / 100 * freeH)
```
  `round` = `Math.round` (demi vers +inf : `floor(v+0.5)`). Le glide **prime** sur le preset (qui n'est qu'un défaut par axe). Overlay plus grand que la zone -> free = 0 -> origine de la zone.
- `overlayArea(display:{bounds?,workArea?}, {platform, displayCount} = {})` : `platform=='linux' && displayCount > 1 && display.bounds` -> `display.bounds` ; sinon `display.workArea || display.bounds`. (`displayCount` absent -> faux.) Raison : issue #32, `_NET_WORKAREA` global sous X11/XWayland.
- `overlayAlign({position, glideX, glideY, draggable})` -> `{x,y}` ∈ `'start'|'center'|'end'` : `draggable` truthy -> `{center,center}` ; sinon par axe `g = clampPercent(glide, preset.axis)` ; `g <= 0 -> 'start'` ; `g >= 100 -> 'end'` ; sinon `'center'`.
- `rotatedSize({width,height,rotation})` : `a = (parseFloat(rotation) || 0) * PI/180` (NaN -> 0) ; `cos=|cos a|` ; `sin=|sin a|` ; `{width: round(w*cos + h*sin), height: round(w*sin + h*cos)}`. Pas de clamp ; rotation négative OK.

Appel réel (`main-window.js#applyMapChange`) : `displayWidth = parseInt(settings.size)` ; `height = displayWidth / img.width * img.height` (flottant non arrondi) ; `rotated = rotatedSize({width: displayWidth, height, rotation: settings.rotation})` ; si `draggable` : `{x: overlayX||0, y: overlayY||0}`, sinon `computeOverlayPosition({workArea: overlayArea(selectedDisplay, {platform: process.platform, displayCount: displays.length}), overlayWidth: rotated.width, overlayHeight: rotated.height, position, glideX, glideY})` ; un seul `setBounds({x,y,width:rotated.width,height:rotated.height})` ; `layout = {box: rotated, align: overlayAlign({position,glideX,glideY,draggable})}`. Écran : `displays[parseInt(monitor)||0] || displays[0] || primary`.

---

## 5. Realms : `realm-catalog.js` + `fallback-realms.js`

### 5.1 `FALLBACK_REALMS` (verbatim ; ensemble de 22 chaînes minuscules, ordre du source)
```
'autohaven wreckers'
'backwater swamp'
'coldwind farm'
'crotus prenn asylum'
'dvarka deepwood'
'forsaken boneyard'
'gideon meat plant'
'grave of glenvale'
'haddonfield'
'hawkins national laboratory'
"léry's memorial institute"      // avec é
"lery's memorial institute"      // sans accent
'ormond'
'raccoon city'
'red forest'
'silent hill'
'sleepless district'
'springwood'
'the decimated borgo'
'the macmillan estate'
'withered isle'
'yamaoka estate'
```
Realms uniquement : un nom de map ici rendrait la map indétectable (OcrMatcher la classerait realm). Nouveau DLC -> à ajouter ici. (`en.json` a 21 realms ; +1 pour la variante sans accent.)

### 5.2 `computeMapNameFolds(englishKeys, realmKeys)` -> `Set<String>`
`realmFolds = { foldName(r) | r ∈ realmKeys }` ; `mapFolds = { f = foldName(k) | k ∈ englishKeys, f ∉ realmFolds }`.
`englishKeys` = union des clés de tous les `src/i18n/*.json` (67 clés, y compris `BUTTON_Continue` -> `button continue`, inoffensif). `realmKeys` = `FALLBACK_REALMS`.
### 5.3 `isRealRealmFolder(folderName, mapNameFolds)` = `!mapNameFolds.has(foldName(folderName))`.

### 5.4 Règle de filtrage des dossiers (`map-detector.js#_loadRealmKeys`, contexte)
`realmKeys := FALLBACK_REALMS`, puis pour chaque `userData/photo/<creator>/<dossier>` qui est un **dossier** : si `isRealRealmFolder(dossier)` -> `realmKeys.add(dossier.toLowerCase())` (minuscule brute, **pas** pliée) ; sinon ignoré (log). Ajout seulement (jamais de retrait ; `reloadRealms` re-scanne après sync). Erreur de scan -> repli seul. Dossier-map ignoré : `Disturbed Ward` (KaiserAleex, SamoelColt). Les dossiers `Macmillan Estate I/II` (StanleyWav) et `Lery's Memorial Institute` (KaiserAleex) sont absents des clés i18n -> **acceptés** comme realms (`macmillan estate i`, `lery's memorial institute`...).

---

## 6. `utils.js`

- `safeJoin(base, rel) -> chemin absolu`
  ```
  if typeof rel != string: throw 'safeJoin: path must be a string'
  if rel contient '\0':    throw 'safeJoin: invalid path'
  root     = path.resolve(base)
  cleaned  = rel.replace(/\\/g,'/').replace(/^\/+/, '')     // \ -> /, retire TOUS les / initiaux
  resolved = path.resolve(root, cleaned)                    // normalise . et .. (lexical, sans I/O ni symlinks)
  relative = path.relative(root, resolved)
  if relative.startsWith('..') || path.isAbsolute(relative): throw `safeJoin: "${rel}" escapes ${root}`
  return resolved
  ```
  Rejetés : non-chaîne (null, nombre…), NUL, tout `..` qui sort de `base` (`../x`, `/../../etc/passwd`, `..\..\Windows\win.ini`, `a/../../b`), voisin de même préfixe (`../dbd-safejoin-base-evil/x.png`). Acceptés : `a/./b/../c.png` -> `base/a/c.png` ; chemin vide -> `base`. Particularités : (1) `relative.startsWith('..')` rejette aussi un premier segment légitime commençant par `..` (`..foo`) ; (2) sous Windows, `C:/x` est résolu en absolu : accepté seulement s'il retombe dans `base` (même lecteur), rejeté sinon ; (3) comparaison insensible à la casse sous win32. Recommandation Rust : normalisation lexicale (`Path::components`), rejeter `ParentDir` qui remonte au-dessus de la racine, `Prefix`/`RootDir` restants, NUL ; **pas** de `canonicalize` (fichiers inexistants).
- `deleteDirectoryContents(dir)` (async) : `readdir`, puis `rm(join(dir,f), {recursive:true, force:true})` pour chaque entrée ; le dossier est conservé. Toute erreur avalée ; seul `ENOENT` n'est pas loggé.
- `ensureDirectoryExistence(filePath) -> bool` : `mkdirSync(dirname(filePath), {recursive:true})` -> `true` ; erreur -> log + `false`.
- `getFilesFromDir(dir) -> string[]` : récursif synchrone, chemins `path.join` complets des **fichiers** uniquement, ordre `readdirSync` ; lève si `dir` illisible.
- `isHttpUrl(url) -> bool` : `new URL(url).protocol ∈ {'http:','https:'}` ; exception de parse -> `false` (parseur WHATWG ; crate `url`). `http:foo` est valide -> true.
- `lockDownWebContents(webContents, shell)` : spécifique Electron. `setWindowOpenHandler` -> `openExternal(url)` puis `{action:'deny'}` ; `will-navigate` : `url == webContents.getURL()` -> laisser passer, sinon `preventDefault` + `openExternal(url)`. `openExternal` n'ouvre que si `isHttpUrl`, sinon `console.warn('Blocked opening non-http(s) URL:', url)` ; échec de `shell.openExternal` loggé.

---

## 7. i18n

- **Fichiers** : `src/i18n/{de,en,es,es-MX,fr,it,ja,ko,pl,pt-BR,ru,th,tr,zh-Hans,zh-Hant}.json` (15 langues). JSON plat `{ "<clé anglaise>": "<libellé jeu localisé>" }`, UTF-8 (CRLF dans au moins `th.json`), 67 entrées chacun, **mêmes 67 clés partout**. `en.json` : valeur == clé (sauf `BUTTON_Continue` = `"CONTINUE"`). Valeurs identiques à l'anglais : de 10, fr 9, it 8, pl 7, es/es-MX/tr 6, pt-BR 5, ru 1, ja/ko/th/zh-Hans/zh-Hant 0. Le fichier est **plat** : la hiérarchie realm -> map n'y est pas encodée.
- **67 clés** (ordre du fichier) = 21 realms + 45 maps + `BUTTON_Continue` :
  The MacMillan Estate (Coal Tower, Groaning Storehouse, Ironworks of Misery, Shelter Woods, Suffocation Pit) · Autohaven Wreckers (`Azarov’s Resting Place` [U+2019], Blood Lodge, Gas Heaven, `Wreckers' Yard` [U+0027], Wretched Shop) · Coldwind Farm (Fractured Cowshed, Rancid Abattoir, Rotten Fields, The Thompson House, Torment Creek) · Crotus Prenn Asylum (Disturbed Ward, Father Campbell's Chapel) · Haddonfield (Lampkin Lane) · Backwater Swamp (The Pale Rose, Grim Pantry) · Léry's Memorial Institute (Treatment Theatre) · Red Forest (Mother's Dwelling, The Temple of Purgation) · Springwood (Badham Preschool) · Gideon Meat Plant (The Game) · Yamaoka Estate (Family Residence, Sanctum of Wrath) · Ormond (Mount Ormond Resort, Ormond Lake Mine) · Hawkins National Laboratory (The Underground Complex) · Grave of Glenvale (Dead Dawg Saloon) · Silent Hill (Midwich Elementary School) · Raccoon City (Raccoon City Police Station East Wing, … West Wing) · Forsaken Boneyard (Eyrie of Crows, Dead Sands) · Withered Isle (Garden of Joy, Greenville Square, Freddy Fazbear's Pizza, Fallen Refuge) · The Decimated Borgo (The Shattered Square, Forgotten Ruins) · Dvarka Deepwood (Toba Landing, Nostromo Wreckage) · Sleepless District (Trickster's Delusion) · `BUTTON_Continue`.
  `BUTTON_Continue` : CONTINUE, FORTFAHREN (de), CONTINUAR (es, es-MX, pt-BR), CONTINUER (fr), CONTINUA (it), 続ける (ja), 계속 (ko), KONTYNUUJ (pl), ПРОДОЛЖИТЬ (ru), ดำเนินการต่อ (th), DEVAM ET (tr), 继续 (zh-Hans), 繼續 (zh-Hant).
- **Résolution du nom localisé** : le renderer **n'affiche aucun** nom localisé (aucune référence i18n côté renderer ; les noms affichés sont ceux des fichiers). L'usage réel est l'**OCR inverse** (`map-detector.js#_loadI18n`) : pour **chaque** fichier du dossier (15 langues fusionnées, sans notion de langue active) et chaque `(englishKey, localized)` :
  - `englishKeys.add(englishKey)` (avant le test `BUTTON_Continue`).
  - `englishKey == 'BUTTON_Continue'` : `continueKeywords.add(localized.toLowerCase().trim())` puis `continue` (aucune entrée reverse).
  - `reverseI18n.set(localized.toLowerCase().trim(), englishKey)` ; `reverseI18n.set(englishKey.toLowerCase().trim(), englishKey)` (le dernier écrit gagne en cas de collision inter-langues).
  - `normLocalized = foldName(localized)`, `normEnglish = foldName(englishKey)` ; `normalizedI18n.set(x, englishKey)` seulement si `x.len > 2` **et** absent (le premier gagne).
  `foldName` vide les langues non latines (ja/ko/ru/th/zh -> `""`, rejeté par `len > 2`) : elles ne passent que par `reverseI18n` (minuscule + trim bruts).
- **`scripts/localization/localization.js`** (outil dev, a priori non porté) : lit `scripts/localization/langs/*.json` (**dossier absent du dépôt** ; format `{"": {GAMEKEY: texte}}`, exige `en`), parcourt `maps/<creator>/<realm>/<fichier>` (tous les fichiers, extension retirée par `path.extname`), associe chaque nom de realm et de map à une clé de jeu via un index inversé des valeurs anglaises, écrit `scripts/localization/i18n/<lang>.json` (`{ "Nom anglais": traduction }`, `JSON.stringify(…, null, 2)`), puis rapporte les non-trouvés avec suggestions (sous-chaîne ≥ 4 car., max 5). `canonical(s)` = NFD sans diacritiques, retire `/[\u2018\u2019'`]s?\b/g` puis `'`, lowercase, espaces compactés, trim ; `normalize(name)` retire deux fois « parenthèse finale » `\s*\([^)]*\)\s*$` et « nombre final » `\s+\d+$` ; index : première clé rencontrée par valeur canonique (longueur > 1). Résolution : alias (nom brut ou normalisé) -> canonique brut -> canonique normalisé. `ALIASES` verbatim : `raccoon city east -> Raccoon City Police Station East Wing` · `raccoon city west -> Raccoon City Police Station West Wing` · `midwich -> Midwich Elementary School` · `badham preeschool 1..5 -> Badham Preschool I|II|III|IV|V`. `BUTTON_Continue` n'est pas produit par le script (ajout manuel).

---

## 8. Inventaire `maps/` (225 fichiers, 6 créateurs, aucun fichier à la racine, arborescence stricte `Creator/Realm/Map.ext`)

| Créateur | Realms (dossiers) | Fichiers | Ext. | Style (CREDITS.md) | Particularités |
|---|---|---|---|---|---|
| DbDLeague | 2 | 9 | png | 3D futuriste | Seulement `Autohaven Wreckers` (Blood Lodge, Gas Heaven, Wreckers' Yard, Wretched Shop) et `The MacMillan Estate` (5 maps ; `Ironworks Of Misery`). Pas d'Azarov. |
| EagerFace | 20 | 39 | jpg | 2D iconographique | `Léry's…` (accent) ; `The Undrground Complex` (faute) ; `Temple Of Purgation` (sans « The ») ; `Sanctum Of Wrath` ; `Ironworks Of Misery` ; `Azarov’s` (U+2019). Pas de Dead Sands / Lake Mine / Forgotten Ruins / Fallen Refuge / Freddy / Sleepless. |
| Hens333 | 21 | 45 | webp | 2D basique | **Seul** à avoir `Sleepless District/Tricksters Delusion.webp` (sans apostrophe) ; `Rancid Abbatoir` (faute) ; `Temple of Purgation` (sans « The ») ; `Léry's` ; `Azarov’s` (U+2019) ; le plus complet. |
| KaiserAleex | 20 | 50 | png | 2D détaillé | Realm `Disturbed Ward` (= map) contenant `Disturbed Ward.png` + `Father Campbell's Chapel.png` ; `Lery's Memorial Institute` (sans accent) ; `The Macmillan Estate` (casse) ; `Wreckers Yard` ; `Badham Preeschool` (faute) ; étages : `The Game 1 (Upper Floor)`, `The Game 2 (Lower Floor)`, `The Game`, `Raccoon City East|West (Lower|Upper Floor)` + `Police Station East|West Wing`, `Midwich (Lower|Upper Floor)` + `Midwich Elementary School`, `Forgotten Ruins (Lower|Upper Floor)` ; `Azarov’s` (U+2019). |
| SamoelColt | 20 | 47 | jpg | 3D | Realm `Disturbed Ward` (fichiers `Crotus Prenn Asylum.jpg`, `Father Cambell's Chapel.jpg` [faute]) ; `The Macmillan Estate` ; `Léry's` ; `Lake Mine` (sans « Ormond ») ; `The Shattered square` (casse) ; `The Game.jpg` + `The Game (2).jpg` ; `Raccoon City Police Station (Lower\|Upper Floor)` (une paire, pas East/West) ; **doubles espaces** : `Midwich  Elementary  School (Lower\|Upper Floor).jpg` ; `Azarov's` (U+0027) ; `Forgotten Ruins (Lower\|Upper Floor)`. |
| StanleyWav | 13 | 35 | jpg (33) + **gif (2)** | 2D détaillé « Istari » | Suffixe ` - Istari` sur tout sauf les 2 gif ; `Macmillan Estate I` / `Macmillan Estate II` (**deux dossiers de realm** ; `Coal Tower 1 - Istari.jpg` / `Coal Tower 2 - Istari.jpg`, etc.) ; `Dead Dawg Saloon EU - Istari.jpg` / `… NA - Istari.jpg` ; `Pale Rose`, `Underground Complex`, `Shattered Square` (sans « The ») ; `Gideon Meat Plant/Gideon Meat Plant.gif` (fichier nommé d'après le realm) et `Silent Hill/Midwich Elementary School.gif` ; `Azarov's` (U+0027) ; `Wreckers Yard - Istari`. Realms absents : Haddonfield, Léry, Ormond, Raccoon City, Red Forest, Springwood, Withered Isle, Yamaoka Estate. |

Extensions : png, jpg, webp, gif (aucune `.jpeg`). Noms de dossier de realm : `The MacMillan Estate` (DbDLeague, EagerFace, Hens333) / `The Macmillan Estate` (KaiserAleex, SamoelColt) / `Macmillan Estate I|II` (StanleyWav) ; `Léry's Memorial Institute` (EagerFace, Hens333, SamoelColt) / `Lery's Memorial Institute` (KaiserAleex) ; `Disturbed Ward` (KaiserAleex, SamoelColt) au lieu de `Crotus Prenn Asylum`. 26 noms de realm distincts au total.
Crédits (`CREDITS.md`) : auteur LucaFontanot ; contributeurs Juli0q, Complexifyed ; assets : DbD League (3D futuriste), SamoelColt (3D, Steam workshop 2899093390), Hens333 (2D basique ; remerciement Mistic pour le Trickster's Map), EagerFace (2D iconographique, dbdmaps.com), KaiserAleex (2D détaillé, twitch), StanleyWav (2D détaillé, twitch). `CONTRIBUTE.md` : tutoriel fork/clone/commit/push/PR ; ajout de map = `git add maps/<Groupe>/<Map>.png` + ligne dans `CREDITS.md` pour un nouveau créateur. AGENTS.md « Adding Maps » : `maps/<Creator>/<Realm>/*.png`, `CREDITS.md`, `node picture-hash.js` (manifest MD5) si besoin.

### 8.1 Anomalies de nommage que le matcher doit absorber
1. **Accents / apostrophes** : `Léry's`/`Lery's` ; `Azarov’s` (U+2019) vs `Azarov's` ; `Wreckers' Yard` vs `Wreckers Yard` ; `Tricksters Delusion` vs `Trickster's Delusion`.
2. **« The » initial** : `The Pale Rose`/`Pale Rose`, `The Underground Complex`/`Underground Complex`, `The Shattered Square`/`Shattered Square`, `The Temple of Purgation`/`Temple Of Purgation`.
3. **Suffixe créateur** ` - Istari` ; **région** `EU`/`NA` (deux fichiers StanleyWav de même canon `dead dawg saloon` : départage par `cleanliness` identique puis **ordre d'insertion** du lookup).
4. **Chiffres de variante** : `Coal Tower 1/2` (StanleyWav, deux realms `Macmillan Estate I|II` : même canon `coal tower` -> premier dans l'ordre d'insertion) ; `The Game 1 (Upper Floor)` ; `The Game (2)`.
5. **Étages entre parenthèses** `(Lower Floor)` / `(Upper Floor)` : retirés ; plusieurs fichiers de même canon -> `cleanliness` (parenthèse +2, chiffre +1, EU/NA +1, ` - ` +0.5, longueur/1000) -> le fichier sans suffixe gagne (`The Game.png` > `The Game 1 (Upper Floor).png`).
6. **Fautes** : `Rancid Abbatoir`, `Badham Preeschool`, `The Undrground Complex`, `Father Cambell's Chapel` -> levenshtein (3+dist) ou préfixe 2 tokens (4).
7. **Casse** : `Ironworks Of Misery`, `Sanctum Of Wrath`, `The Shattered square`, `The MacMillan`/`Macmillan`.
8. **Espaces doubles** : `Midwich  Elementary  School` (SamoelColt), absorbés par `foldName`.
9. **Mot en trop/en moins** : `Lake Mine` vs `Ormond Lake Mine` ; `Midwich (…)` vs `Midwich Elementary School` ; `Raccoon City East (…)` vs `Raccoon City Police Station East Wing` (sous-séquence, score 2) ; `Raccoon City Police Station (Lower Floor)` (SamoelColt) répond aux **deux** ailes East/West.
10. **Realm/map inversés ou confondus** : dossier `Disturbed Ward/` (map) contenant `Crotus Prenn Asylum.jpg` (SamoelColt) ou `Disturbed Ward.png` (KaiserAleex) ; `Gideon Meat Plant/Gideon Meat Plant.gif` (map nommée comme le realm) ; `Silent Hill/Midwich Elementary School.gif` ; `Macmillan Estate I|II` comme noms de realm (canon `macmillan estate i` ≠ `macmillan estate`).
11. **Extensions variées** : le lookup contient l'extension ; `fileBaseName` la retire (attention aux points dans un nom : `stripExtension` mutilerait `Dr. X`, aucun cas réel).

### 8.2 Résultats croisés (fallback:false), exécutés sur l'arborescence réelle
Pour chaque fichier F et chaque créateur C : `findClosestMapMatch(logicalMapKeyFromPath(F), lookup, C, {fallback:false})` (lookup = tous les fichiers de `maps/`, ordre créateurs/realms/fichiers alphabétique, valeur = `'/'+clé`) -> 1350 combinaisons : 253 `null`, dont tous sauf un correspondent à une map absente chez C (DbDLeague 166, StanleyWav 60, EagerFace 17, KaiserAleex 8, SamoelColt 2) ; 84 résolutions vers un canon différent. Cas à garder en test de parité :
- **Anomalie** : `Disturbed Ward/Disturbed Ward` (KaiserAleex) -> SamoelColt : **null** (SamoelColt a `Disturbed Ward/Crotus Prenn Asylum.jpg`).
- `Crotus Prenn Asylum/Disturbed Ward` (Eager/Hens/Stanley) -> SamoelColt : `/SamoelColt/Disturbed Ward/Crotus Prenn Asylum.jpg` ; `Crotus Prenn Asylum/Father Campbell's Chapel` -> `/SamoelColt/Disturbed Ward/Father Cambell's Chapel.jpg`.
- `Disturbed Ward/Crotus Prenn Asylum` (SamoelColt) -> KaiserAleex `Disturbed Ward/Disturbed Ward.png` ; -> Eager/Hens `Crotus Prenn Asylum/Disturbed Ward.*` ; -> Stanley `Crotus Prenn Asylum/Disturbed Ward - Istari.jpg`.
- `Gideon Meat Plant/The Game` (toute source) -> StanleyWav : `Gideon Meat Plant/Gideon Meat Plant.gif` ; `Gideon Meat Plant/Gideon Meat Plant` (Stanley) -> `The Game.*` chez Eager/Hens/Kaiser/Samoel.
- `Raccoon City/…East Wing` et `…West Wing` -> SamoelColt : `Raccoon City Police Station (Lower Floor).jpg` (les deux) ; `Raccoon City/Raccoon City Police Station (Upper Floor)` (Samoel) -> `…East Wing.*` (Eager, Hens, Kaiser) ; Kaiser `Raccoon City East|West (Lower|Upper Floor)` -> Eager/Hens `…East|West Wing.*`, Samoel `(Lower Floor).jpg`.
- `Silent Hill/Midwich (Lower|Upper Floor)` (Kaiser) -> Eager/Hens `Midwich Elementary School.*`, Stanley `.gif`, Samoel `Midwich  Elementary  School (Lower Floor).jpg` (les deux étages -> Lower).
- `Ormond/Ormond Lake Mine` <-> `Ormond/Lake Mine` (SamoelColt) ; `Springwood/Badham Preschool` <-> `Badham Preeschool` ; `Hawkins National Laboratory/The Underground Complex` <-> `The Undrground Complex` (EagerFace) <-> `Underground Complex - Istari` ; `Coldwind Farm/Rancid Abattoir` <-> `Rancid Abbatoir`.
Régénération du golden : charger `map-match.js`, `lk[F] = '/'+F` pour chaque fichier, double boucle F x C, sérialiser `[F, key, C, result]`.

---

## 9. Cas de test à reproduire (toutes les assertions)

Convention : valeurs de `lookup` = clé préfixée de `/`. `fb=false` = `{fallback:false}`. Égalités strictes.

### 9.1 `test/map-match.test.js` (18 tests)
Fixtures (ordre d'insertion = ordre listé ; il peut départager des égalités) :
- `lookup` : `SamoelColt/The Macmillan Estate/Coal Tower.png` ; `EagerFace/The Macmillan Estate/Coal Tower.png` ; `SamoelColt/The Macmillan Estate/Shelter Woods.png` ; `Hens333/Autohaven Wreckers/Blood Lodge.png`.
- `stanleyLookup` = lookup + `StanleyWav/Macmillan Estate I/Coal Tower 1 - Istari.jpg` ; `StanleyWav/Autohaven Wreckers/Blood Lodge - Istari.jpg`.
- `mixedLookup` = stanleyLookup + `DbDLeague/The MacMillan Estate/Coal Tower.png` ; `DbDLeague/The MacMillan Estate/Ironworks Of Misery.png` ; `DbDLeague/Autohaven Wreckers/Wreckers' Yard.png` ; `StanleyWav/Autohaven Wreckers/Wreckers Yard - Istari.jpg` ; `Hens333/Autohaven Wreckers/Azarov’s Resting Place.webp` (U+2019) ; `SamoelColt/Autohaven Wreckers/Azarov's Resting Place.png` (U+0027) ; `KaiserAleex/Lery's Memorial Institute/Treatment Theatre.png` ; `SamoelColt/Léry's Memorial Institute/Treatment Theatre.png`.
- `catalogLookup` = mixedLookup + `StanleyWav/Backwater Swamp/Pale Rose - Istari.jpg` ; `StanleyWav/Grave of Glenvale/Dead Dawg Saloon EU - Istari.jpg` ; `StanleyWav/Hawkins National Laboratory/Underground Complex - Istari.jpg` ; `StanleyWav/The Decimated Borgo/Shattered Square - Istari.jpg` ; `StanleyWav/Gideon Meat Plant/Gideon Meat Plant.gif` ; `SamoelColt/Disturbed Ward/Crotus Prenn Asylum.jpg` ; `SamoelColt/Disturbed Ward/Father Cambell's Chapel.jpg` ; `SamoelColt/Gideon Meat Plant/The Game.jpg` ; `SamoelColt/Gideon Meat Plant/The Game (2).jpg` ; `SamoelColt/Ormond/Lake Mine.jpg` ; `SamoelColt/Raccoon City/Raccoon City Police Station (Lower Floor).jpg` ; `Hens333/Coldwind Farm/Rancid Abbatoir.webp` ; `KaiserAleex/Springwood/Badham Preeschool.png` ; `KaiserAleex/Red Forest/The Temple of Purgation.png` ; `EagerFace/Red Forest/Temple Of Purgation.jpg` ; `EagerFace/Hawkins National Laboratory/The Undrground Complex.jpg` ; `Hens333/Raccoon City/Raccoon City Police Station East Wing.webp` ; `Hens333/Raccoon City/Raccoon City Police Station West Wing.webp` ; `KaiserAleex/Raccoon City/Raccoon City East (Lower Floor).png`.

**logicalMapKeyFromPath**
1. `/SamoelColt/The Macmillan Estate/Coal Tower.png` -> `The Macmillan Estate/Coal Tower` ; `\EagerFace\The Macmillan Estate\Coal Tower.png` -> `The Macmillan Estate/Coal Tower`.
2. `/mymap.png` -> `null` ; `''` -> `null`.

**findClosestMapMatch (lookup)**
3. (`The Macmillan Estate/Coal Tower`, lookup, `EagerFace`) -> `/EagerFace/The Macmillan Estate/Coal Tower.png`.
4. (`Autohaven Wreckers/Blood Lodge`, lookup, `EagerFace`) -> `/Hens333/Autohaven Wreckers/Blood Lodge.png` (fallback).
5. idem avec `fb=false` -> `null`.
6. identity = `logicalMapKeyFromPath(lookup['SamoelColt/The Macmillan Estate/Coal Tower.png'])` ; (identity, lookup, `EagerFace`, fb=false) -> `/EagerFace/The Macmillan Estate/Coal Tower.png`.

**stanleyLookup**
7. (`The Macmillan Estate/Coal Tower`, `StanleyWav`, fb=false) -> `/StanleyWav/Macmillan Estate I/Coal Tower 1 - Istari.jpg` ; (`Autohaven Wreckers/Blood Lodge`, `StanleyWav`, fb=false) -> `/StanleyWav/Autohaven Wreckers/Blood Lodge - Istari.jpg`.
8. identity = `logicalMapKeyFromPath(stanleyLookup['StanleyWav/Macmillan Estate I/Coal Tower 1 - Istari.jpg'])` (= `Macmillan Estate I/Coal Tower 1 - Istari`) ; (identity, stanleyLookup, `EagerFace`, fb=false) -> `/EagerFace/The Macmillan Estate/Coal Tower.png`.

**mixedLookup (fb=false)**
9. (`Autohaven Wreckers/Wreckers' Yard`, `StanleyWav`) -> `/StanleyWav/Autohaven Wreckers/Wreckers Yard - Istari.jpg` ; (`Autohaven Wreckers/Azarov's Resting Place`, `Hens333`) -> `/Hens333/Autohaven Wreckers/Azarov’s Resting Place.webp` ; (`The Macmillan Estate/Ironworks of Misery`, `DbDLeague`) -> `/DbDLeague/The MacMillan Estate/Ironworks Of Misery.png` ; (`Léry's Memorial Institute/Treatment Theatre`, `KaiserAleex`) -> `/KaiserAleex/Lery's Memorial Institute/Treatment Theatre.png`.
10. (`Autohaven Wreckers/Blood Lodge`, mixedLookup, `DbDLeague`, fb=false) -> `null`.

**catalogLookup (fb=false)**
11. (`Backwater Swamp/The Pale Rose`, `StanleyWav`) -> `/StanleyWav/Backwater Swamp/Pale Rose - Istari.jpg` ; (`Grave of Glenvale/Dead Dawg Saloon`, `StanleyWav`) -> `/StanleyWav/Grave of Glenvale/Dead Dawg Saloon EU - Istari.jpg` ; (`Hawkins National Laboratory/The Underground Complex`, `StanleyWav`) -> `/StanleyWav/Hawkins National Laboratory/Underground Complex - Istari.jpg` ; (`The Decimated Borgo/The Shattered Square`, `StanleyWav`) -> `/StanleyWav/The Decimated Borgo/Shattered Square - Istari.jpg`.
12. (`Gideon Meat Plant/The Game`, `SamoelColt`) -> `/SamoelColt/Gideon Meat Plant/The Game.jpg` (préfère le non suffixé à `(2)`).
13. (`Coldwind Farm/Rancid Abattoir`, `Hens333`) -> `/Hens333/Coldwind Farm/Rancid Abbatoir.webp` ; (`Crotus Prenn Asylum/Father Campbell's Chapel`, `SamoelColt`) -> `/SamoelColt/Disturbed Ward/Father Cambell's Chapel.jpg` ; (`Springwood/Badham Preschool`, `KaiserAleex`) -> `/KaiserAleex/Springwood/Badham Preeschool.png` ; (`Ormond/Ormond Lake Mine`, `SamoelColt`) -> `/SamoelColt/Ormond/Lake Mine.jpg` ; (`Red Forest/Temple of Purgation`, `KaiserAleex`) -> `/KaiserAleex/Red Forest/The Temple of Purgation.png` ; (`Hawkins National Laboratory/The Underground Complex`, `EagerFace`) -> `/EagerFace/Hawkins National Laboratory/The Undrground Complex.jpg`.
14. (`Gideon Meat Plant/The Game`, `StanleyWav`) -> `/StanleyWav/Gideon Meat Plant/Gideon Meat Plant.gif` ; (`Crotus Prenn Asylum/Disturbed Ward`, `SamoelColt`) -> `/SamoelColt/Disturbed Ward/Crotus Prenn Asylum.jpg` ; (`Raccoon City/Raccoon City Police Station East Wing`, `SamoelColt`) -> `/SamoelColt/Raccoon City/Raccoon City Police Station (Lower Floor).jpg` ; (`Raccoon City/Raccoon City East (Lower Floor)`, `Hens333`) -> `/Hens333/Raccoon City/Raccoon City Police Station East Wing.webp`.

**parseMapPath** (égalité profonde `{creator, realm, map, base}`)
15. `/SamoelColt/The Macmillan Estate/Coal Tower.png` -> `{creator:'SamoelColt', realm:'The Macmillan Estate', map:'Coal Tower.png', base:'Coal Tower'}`.
16. `\EagerFace\The Macmillan Estate\Coal Tower.png` et `EagerFace/The Macmillan Estate/Coal Tower.png` -> `{creator:'EagerFace', realm:'The Macmillan Estate', map:'Coal Tower.png', base:'Coal Tower'}`.
17. `/My Custom Map.png` -> `{creator:'Custom', realm:'Custom', map:'My Custom Map.png', base:'My Custom Map'}`.
18. `''`, `null`, `undefined` -> `null`.

### 9.2 `test/overlay-position.test.js` (17 tests)
`workArea={x:0,y:0,width:1920,height:1080}` ; `pos(o)` = `computeOverlayPosition({workArea, overlayWidth:320, overlayHeight:320, position:"1", glideX:null, glideY:null, ...o})` (libre = 1600 x 760).
1. Preset par défaut : position `"1"` -> `{0,0}` ; `"2"` -> `{1600,0}` ; `"3"` -> `{0,760}` ; `"4"` -> `{1600,760}`.
2. `pos({position:4})` == `pos({position:"4"})`.
3. glide 0/0 -> `{0,0}` ; glide 100/100 -> `{1600,760}`.
4. glideX 50, glideY 25 -> `{800,190}`.
5. position `"4"`, glide 0/0 -> `{0,0}` ; position `"4"`, glide 50/50 -> `{800,380}`.
6. position `"4"`, glideX 50, glideY null -> `{800,760}`.
7. workArea `{x:1920,y:40,width:1920,height:1040}`, overlay 320x320, position `"1"`, glide 100/100 -> `{x:1920+1600, y:40+720}`.
8. overlay 2500x1500, workArea 1920x1080, position `"4"`, glide 100/100 -> `{0,0}`.
9. position `"2"`, glideX `"abc"`, glideY `undefined` -> `{1600,0}` ; position `"3"`, glideX `null`, glideY `NaN` -> `{0,760}`.
10. glideX 250, glideY -250 -> `{1600,0}`.
11. `rotatedSize({width:300,height:200,rotation})` : 0 -> `{300,200}` ; 180 -> `{300,200}` ; 90 -> `{width:200,height:300}` ; 270 -> `{200,300}`.
12. `rotatedSize({100,100,45})` : width == height == `round(100*SQRT_2)` (141).
13. rotation `null` et `"abc"` -> `{300,200}`.
14. `presetToGlide("2")` -> `{x:100,y:0}` ; `presetToGlide(3)` -> `{x:0,y:100}` ; `presetToGlide("bogus")` -> `{x:0,y:0}`.
15. `overlayAlign` : `{position:"1",glideX:0,glideY:0}` -> `{x:'start',y:'start'}` ; `{"1",100,100}` -> `{'end','end'}` ; `{"4",null,null}` -> `{'end','end'}` ; `{"2",40,null}` -> `{x:'center',y:'start'}` ; `{"1",0,0,draggable:true}` -> `{'center','center'}`.
16. Issue #32 : display `{bounds:{x:1920,y:0,width:2560,height:1440}, workArea:{x:1920,y:0,width:2560,height:1036}}`, `overlayArea(display,{platform:'linux',displayCount:3})` -> `display.bounds` ; puis `computeOverlayPosition({workArea: ce résultat, overlayWidth:320, overlayHeight:320, position:"3", glideX:null, glideY:null}).y` == `1440 - 320` (1120).
17. display `{bounds:{0,0,1920,1080}, workArea:{0,0,1920,1040}}` : `{platform:'win32',displayCount:3}` -> `workArea` ; `{platform:'linux',displayCount:1}` -> `workArea`.

### 9.3 `test/utils.test.js` (6 tests) ; `base = path.resolve(os.tmpdir(), 'dbd-safejoin-base')`
1. `safeJoin(base,'/Creator/Realm/Map.png')` == `join(base,'Creator','Realm','Map.png')` ; idem pour `'\Creator\Realm\Map.png'` ; `safeJoin(base,'a/./b/../c.png')` == `join(base,'a','c.png')`.
2. Doivent échouer : `'../outside.png'`, `'/../../etc/passwd'`, `'..\..\Windows\win.ini'`, `'a/../../b'`, `'bad\0name'`, `null`.
3. Doit échouer : `'../dbd-safejoin-base-evil/x.png'` (voisin de même préfixe).
4. `isHttpUrl` : vrai pour `https://dbdmap.lucaservers.com`, `http://example.com/a` ; faux pour `file:///etc/passwd`, `javascript:alert(1)`, `smb://host/share`, `not a url`.
5. `ensureDirectoryExistence(root/a/b/c/f.png)` == `true` (crée les parents) ; après écriture de `f.png` et `top.png`, `deleteDirectoryContents(root)` -> `root` existe encore et `readdir(root) == []` ; `deleteDirectoryContents(root/missing)` ne lève pas.
6. (`UserData.computePhotoHashes(root)`, hors `utils.js`, contrat) : fichier `Creator/Realm/Map.png` = `hello` -> `{'/Creator/Realm/Map.png':'5d41402abc4b2a76b9719d911017c592'}` ; `.md5cache.json` (racine) contient `cache['/Creator/Realm/Map.png'].md5` identique ; hit de cache (même `size` + `mtimeMs`) approuvé sans relire : après réécriture du cache avec `md5:'cached'`, résultat `{'/Creator/Realm/Map.png':'cached'}` ; fichier réécrit `hello world` -> `'5eb63bbbe01eeed093cb22bb8f5acdc3'` ; dossier `Creator` supprimé -> `{}`. Clés `/relatif/avec/slash`, fichier de cache masqué, écriture `.tmp` + rename seulement si dirty ou nombre d'entrées différent.

### 9.4 `test/map-detector/realm-catalog.test.js` (3 tests)
`englishKeys = Object.keys(en.json)` ; `FALLBACK_REALMS` = §5.1.
1. `foldName("Léry's Memorial Institute")` == `'lerys memorial institute'` ; `foldName('The Decimated Borgo')` == `'the decimated borgo'` ; `foldName('Disturbed Ward')` == `'disturbed ward'`.
2. `mapFolds = computeMapNameFolds(englishKeys, FALLBACK_REALMS)` : `has(foldName('Disturbed Ward'))` == true ; `has(foldName('The MacMillan Estate'))`, `has(foldName('Crotus Prenn Asylum'))`, `has(foldName('Sleepless District'))`, `has(foldName('Gideon Meat Plant'))` == false.
3. `isRealRealmFolder` : `'Disturbed Ward'` -> false ; `'disturbed ward'` -> false ; `'Crotus Prenn Asylum'` -> true ; `'Sleepless District'` -> true ; `'Haddonfield'` -> true.

### 9.5 Vecteurs complémentaires (sorties JS réelles, hors tests upstream, à ajouter pour la parité)
`foldName` : `"Léry's Memorial Institute"` -> `lerys memorial institute` ; `"Azarov’s Resting Place"` -> `azarovs resting place` ; `"Wreckers' Yard"` -> `wreckers yard` ; `"  Ünï  Çödé!! "` -> `uni code` ; `"‘quoted’"` -> `quoted` ; `"A_B--C"` -> `a b c` ; `"Midwich  Elementary  School (Lower Floor)"` -> `midwich elementary school lower floor` ; ``"Ça va`bien´ok"`` -> `ca vabienok` ; `"İstanbul"` -> `istanbul` ; `"ß"` -> `""` ; `"Ωmega"` -> `mega` ; `"日本語"` -> `""` ; `""`/`null`/`undefined` -> `""` ; `"x\u0301y"` -> `xy` ; `"ﬁ"` -> `""`.
`levenshtein` : (`""`,`abc`)=3 ; (`kitten`,`sitting`)=3 ; (`abc`,`abc`)=0 ; (`rancid abattoir`,`rancid abbatoir`)=2 ; (`badham preschool`,`badham preeschool`)=1 ; (`a`,`b`)=1 ; (`ab`,`ba`)=2 ; (`flaw`,`lawn`)=2.
`canonicalMapName` (cleanliness entre parenthèses, tolérance 1e-9) : `Coal Tower 1 - Istari` -> `coal tower` (1.521) ; `The Pale Rose` -> `pale rose` (0.013) ; `The Game (2)` -> `game` (3.012) ; `Wreckers' Yard` -> `wreckers yard` (0.014) ; `Dead Dawg Saloon EU - Istari` -> `dead dawg saloon` (1.528) ; `Dead Dawg Saloon NA - Istari` -> `dead dawg saloon` (1.528) ; `Raccoon City East (Lower Floor)` -> `raccoon city east` (2.031) ; `Midwich  Elementary  School (Lower Floor)` -> `midwich elementary school` (2.041) ; `Forgotten Ruins (Upper Floor)` -> `forgotten ruins` (2.029) ; `The` -> `the` (0.003) ; `The ` -> `the` ; `Macmillan Estate I` -> `macmillan estate i` (0.018) ; `Coal-Tower - x - y` -> `coal tower` (0.518) ; `NA` -> `""` (1.002) ; `The EU` -> `the` (1.006) ; `Apollo 11 Base` -> `apollo base` (1.014) ; `  - x` -> `x` (0.505) ; `Tricksters Delusion`/`Trickster's Delusion` -> `tricksters delusion` ; `(only)` -> `""` (2.006) ; `Raccoon City Police Station (Lower Floor)` -> `raccoon city police station` (2.041) ; `Underground Complex - Istari` -> `underground complex` (0.528) ; `Badham Preeschool` -> `badham preeschool` (0.017).
`splitRealmMap` : `the macmillan estate/coal tower` -> (`the macmillan estate`,`coal tower`) ; `realm/map.png` -> (`realm`,`map`) ; `a/b/c/d.png` -> (`c`,`d`) ; `map` -> (`''`,`map`) ; `''` -> (`''`,`''`) ; `/x/` -> (`''`,`x`) ; `foo.bar/baz` -> (`''`,`foo`) ; `dr. x/y` -> (`''`,`dr`).
`parseMapPath` : `a/b` -> `{Custom,Custom,'b','b'}` ; `a/b/c/d.png` -> `{creator:'a', realm:'c', map:'d.png', base:'d'}` ; `Map.png` -> Custom, base `Map` ; `/` et `//` -> null ; `a//b/c.png` -> `{a,b,'c.png','c'}` ; `x.tar.gz` -> base `x.tar` ; `/a/b/.hidden` -> map `.hidden`, base `""` ; `a/b/c.` -> base `c.`.
`logicalMapKeyFromPath` : `a/b` -> null ; `x/y/z/w.png` -> `z/w` ; `a/b/c` -> `b/c` ; `/a/b/.png` -> null ; `a/b/c.d.png` -> `b/c.d`.

---

## 10. Pièges de portage

1. `pathLookup` **ordonné** (IndexMap) ; `find` = premier ; égalités de `pickBestKey` = premier.
2. `foldName` : classe d'apostrophes = `' ` ´ ’` uniquement (pas `‘`) ; apostrophes supprimées **avant** conversion en espaces ; NFD (pas NFKD) ; non-ASCII non décomposable -> séparateur.
3. `\b`, `\d`, `\s` : sémantique ASCII JS. Rust `regex` : `(?-u)` ou boucles manuelles. `\s`/`trim()` JS incluent U+FEFF et les espaces Unicode (impact sur le `trim()` initial de `canonicalMapName` et `normalizedKey`).
4. `stripExtension` opère sur la chaîne entière (avant split dans `splitRealmMap`), sur le dernier `.` seulement.
5. `exactMatch` n'est jamais vrai pour une clé de détection `Realm/Map` (pas de créateur) ; le gros du travail est fait par le **partiel** (sous-chaîne pliée), puis `nameScore`.
6. Valeur retournée = valeur du dictionnaire, jamais la clé.
7. Le préfixe créateur filtre sur `"{preferred}/"` en minuscule ; sans `fallback` un échec = `null` (jamais d'artiste substitué).
8. `Math.round` (demi vers +inf) et ordre d'évaluation `gx / 100 * freeW`.
9. `parseFloat` permissif (préfixe numérique) pour glide/rotation ; `parseInt` pour `size`/`monitor` côté appelant.
10. `safeJoin` : rejet sur préfixe `..` (même `..foo`), pas de résolution de symlink ; ne pas utiliser `canonicalize`.
11. i18n : 15 langues fusionnées dans la table inverse (pas de langue active) ; `foldName` vide les langues non latines (seul `reverseI18n` brut les sert) ; l'UI n'affiche aucun nom traduit.
12. `FALLBACK_REALMS` contient volontairement les deux graphies de Léry ; `computeMapNameFolds` ne filtre que les clés i18n : tout dossier absent de `en.json` devient un realm.
