# Publication et sécurité du dépôt

Ce que fait la CI, comment sort une version, où vit la clé de signature et quoi faire quand ça casse.

## Workflows

| Fichier | Déclencheurs | Rôle |
|---|---|---|
| `.github/workflows/ci.yml` | PR, push `main` | rustfmt ; Clippy wasm32 + `trunk build` (Ubuntu) ; Clippy natif + tests (Windows), y compris les tests de détection de bout en bout sur les captures upstream et les modèles OCR (cache) |
| `.github/workflows/security.yml` | PR, push `main`, lundi | CodeQL (`rust`, `actions`, `javascript-typescript`), cargo-deny (`deny.toml`), gitleaks (historique complet), zizmor (workflows) |
| `.github/workflows/scorecard.yml` | push `main`, lundi, règles de protection | OpenSSF Scorecard → code scanning + badge ; ses avis OSV ignorés à bon escient sont justifiés dans `osv-scanner.toml` |
| `.github/workflows/fuzz.yml` | PR touchant `crates/core`, `crates/services` ou `fuzz/`, dimanche, manuel | ClusterFuzzLite : 5 min de fuzzing par PR, 30 min en lot chaque semaine (corpus conservé en artefacts) |
| `.github/workflows/release.yml` | push `main`, manuel | release-please, build et signature de l'installeur, attestation, publication |

Principes communs : permissions en lecture au niveau du workflow, élevées par job ; actions épinglées par SHA (Dependabot les fait monter) ; `persist-credentials: false` sur chaque checkout ; toolchain épinglée dans `rust-toolchain.toml`.

## Sortir une version

1. Chaque push sur `main` met à jour la PR « chore: publier la version X.Y.Z » ouverte par release-please. Elle monte la version dans `Cargo.toml` (`[workspace.package]`) et écrit `CHANGELOG.md` à partir des Conventional Commits (`feat`, `fix`, `perf`, `revert` ; les autres types sont masqués).
   Le job `lockfile` ajoute ensuite à cette branche un commit `cargo update --workspace` : release-please ne sait pas modifier les entrées du workspace dans `Cargo.lock`, et les builds `--locked` échoueraient sur un lockfile en retard.
2. Merger cette PR (squash) déclenche, dans le même run :
   - le tag `vX.Y.Z` et une release **brouillon** ;
   - le build de l'installeur NSIS sous Windows, depuis le commit tagué, signé pour l'updater ;
   - l'attestation de provenance SLSA de l'installeur ;
   - l'upload de `dbd-map-overlay_X.Y.Z_x64-setup.exe`, de sa `.sig`, de sa provenance (`.intoto.jsonl`), de `latest.json` et de `SHA256SUMS.txt`, puis la publication de la release (marquée *latest*).
3. Les apps installées lisent `releases/latest/download/latest.json` au démarrage, téléchargent la mise à jour et l'installent à la fermeture.

La release reste en brouillon tant que les fichiers ne sont pas tous attachés : `latest.json` ne pointe jamais vers un installeur absent.

Version de départ : `initial-version` 0.1.0 (`release-please-config.json`), le manifeste `.release-please-manifest.json` est vide jusqu'à la première release. Avant 1.0, un `feat!`/`BREAKING CHANGE` monte la mineure (`bump-minor-pre-major`).

La PR de release est ouverte par `github-actions` : ses runs `ci` et `security` restent en attente d'approbation (*Approve and run workflows* dans la PR). Les approuver avant de merger ; ne pas rendre de check obligatoire sur `main` sans cette étape, sinon la PR reste bloquée.

### Tester le build sans publier

*Actions → release → Run workflow* sur `main` : seul le job de build tourne et dépose l'installeur signé et `latest.json` en artefact du run.

### Quand un run de release échoue

- Échec du build ou de la publication : *Re-run failed jobs* sur le même run. Les sorties de release-please (tag, création) sont conservées, la release brouillon attend.
- Ne jamais supprimer ni déplacer un tag `v*` : le ruleset `release-tags` l'interdit, et release-please s'en sert pour calculer la version suivante.

## Clé de signature de l'updater

Paire minisign générée par `cargo tauri signer generate`, protégée par mot de passe.

| Élément | Où |
|---|---|
| Clé publique | `app/tauri.conf.json` → `plugins.updater.pubkey` (embarquée dans chaque build) |
| Clé privée, clé publique, mot de passe | coffre, projet `dbd-map-overlay-ruste` : `.tauri/updater.key`, `.tauri/updater.key.pub`, `.tauri/updater.env` (`coffre deployer dbd-map-overlay-ruste`) |
| Secrets CI | environnement GitHub `release` (déploiement limité à `main`) : `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` |

`.tauri/` est ignoré par git. Les secrets de l'environnement se dérivent du coffre :

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY --env release < .tauri/updater.key
```

**Perdre la clé privée casse les mises à jour** de toutes les installations existantes : elles n'acceptent que des mises à jour signées par elle.

Changer de clé (fuite, rotation) :

1. Générer la nouvelle paire et la ranger au coffre.
2. Publier une version qui embarque la **nouvelle** clé publique mais est signée avec l'**ancienne** clé privée (les installations existantes la vérifient avec l'ancienne).
3. Passer ensuite les secrets de l'environnement `release` sur la nouvelle clé.

En cas de fuite, les installations restent exposées jusqu'à l'étape 2 : la publier sans attendre.

## Réglages du dépôt

Posés via l'API GitHub, hors du code :

- dépôt public ; wiki désactivé ; suppression des branches après merge ;
- alertes et correctifs de sécurité Dependabot ; signalement privé de vulnérabilités ; secret scanning et push protection ;
- workflows : `GITHUB_TOKEN` en lecture par défaut, création de PR autorisée (release-please) ;
- ruleset `main` : ni suppression ni force-push (pas de PR obligatoire : le mainteneur pousse directement) ;
- ruleset `release-tags` (`v*`) : ni suppression, ni déplacement, ni force-push ;
- environnement `release` : branche de déploiement `main` uniquement ;
- labels des formulaires d'issues : `bug`, `enhancement`, `detection`, `triage`, `ci`.

## Limites connues

- **Pas de signature Authenticode** : SmartScreen avertit au premier lancement. Pistes gratuites pour un projet open source : SignPath Foundation, Azure Trusted Signing.
- **Modèles OCR vérifiés sur leur taille, pas sur une empreinte** : leur intégrité repose sur TLS. Épingler un SHA-256 par modèle dans `crates/ocr/src/catalog.rs` fermerait ce point.
- **Licences tierces** : les notices des crates liées dans le binaire ne sont pas encore jointes aux releases (piste : `cargo about`).
- **Windows x64 uniquement** : Linux n'est ni construit ni vérifié (`docs/parite.md`).
