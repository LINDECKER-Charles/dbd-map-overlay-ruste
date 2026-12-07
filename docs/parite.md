# Parité avec DBD Map Overlay (upstream 1.7.2)

Référence : `docs/upstream/*.md`, la cartographie du code Electron.

## Matrice

| Fonction | Statut | Où |
|---|---|---|
| Galerie des maps : recherche floue, filtre par créateur, regroupement par realm | portée | `dbd-core::catalog`, UI |
| Synchro des maps depuis `generated-pictures` (MD5, `.part`, 4 en parallèle, jamais de suppression sur catalogue vide ou partiel) | portée | `dbd-services::photo_sync` |
| Maps perso : import, suppression | portée | `app::library` |
| Overlay transparent, click-through, topmost, 4 coins + glissières, taille, opacité, rotation, moniteur, mode glisser | portée | `app::overlay`, `app::player` |
| Fenêtre OBS (fond vert) | portée | `app::overlay` |
| Aperçu de l'overlay pendant les réglages | portée | `app::player`, `app::preview` |
| Lobby partagé : créer, rejoindre, ouvrir/fermer, quitter, polling 15 s, rotation partagée, maps perso en base64, preuve de travail | portée | `dbd-services::lobby`, `app::lobby` |
| Raccourcis système (lobby, masquer, rotation, détection F8) et par map (`hotkeys.json`) | portée | `app::hotkeys` |
| Détection automatique (machine à états) et par raccourci, fin de partie, lobbies perso | portée | `dbd-detector` |
| OCR PP-OCRv5, 14 langues, téléchargement des modèles | portée | `dbd-ocr` |
| Créateur préféré, repli sur un autre créateur, remappage sans repli au changement de créateur | portée | `dbd-core::matcher`, `app::player` |
| Docs distantes (FAQ, nouveautés, crédits, confidentialité) | portée | `dbd-services::docs` |
| Pages Stream Deck (StreamController) | portée | `dbd-services::streamdeck` |
| `show-map=` en argument, instance unique | portée | `app::lib` |
| Zone de notification, réduire dans la zone de notification | portée | `app::tray` |
| Journal de débogage | portée | `app::logs`, `save_debug_log` |
| Mise à jour automatique | portée, signée, servie par les releases GitHub du portage | `app::updater`, `docs/publication.md` |
| Relance XWayland, réglages spécifiques Linux | non vérifiée | — |

## Écarts assumés

### Architecture

1. **L'état vit dans le backend**, ce qui couvre :
   - le player ;
   - le lobby et son polling ;
   - les effets de la détection ;
   - les raccourcis.

   Fenêtre masquée dans la zone de notification, les raccourcis, le lobby et la détection continuent de fonctionner. Upstream laissait cette logique au renderer.
2. **Les raccourcis sont enregistrés au démarrage.** Upstream ne les enregistrait qu'au premier `load-hotkeys` du renderer. Ils sont aussi suspendus pendant la capture d'un raccourci.
3. **Les pages overlay et OBS n'ont accès qu'à deux commandes**, via les capabilities.

### Comportement

4. **Lobby, type de l'id** : l'id est renvoyé au serveur dans le type JSON reçu (nombre ou chaîne). Upstream le transmettait tel quel ; une conversion systématique en nombre aurait été un pari.
5. **Lobby, map standard** : si le chemin exact est absent localement, le matcher cherche la même map chez un autre créateur. Upstream ignorait la map.
6. **Lobby, écho** : la map standard qu'on vient de partager, renvoyée par le poll suivant, n'est pas ré-affichée. Une map perso partagée revient en image du lobby, comme upstream : le serveur ne permet pas de la reconnaître.
7. **`show-map=` au premier lancement** : il est aussi traité quand l'app n'était pas lancée. Upstream ne le lisait que depuis une seconde instance.
8. **Seconde instance sans argument** : elle ramène la fenêtre existante au premier plan, au lieu d'afficher un dialogue « déjà lancée ».
9. **Notifications** : « map détectée », « créateur de repli », « aucune image locale », « fin de partie », « lobby injoignable » et « échec de synchro » s'affichent en toast. Upstream ne les écrivait que dans les journaux.
10. **Maps perso** :
    - le nom est assaini (séparateurs et points remplacés) ;
    - le format est déduit des octets (PNG, JPEG, WebP, GIF) ;
    - la taille est limitée à 20 Mio ;
    - une map du même nom est remplacée.
11. **Miniatures** : elles sont générées par le backend (480 px, JPEG si l'image est opaque, WebP sans perte sinon) avec purge des orphelines. Upstream les générait dans le renderer.
12. **Stream Deck** : le préfixe de commande par défaut est `dbd-map-overlay`, le binaire de ce portage, au lieu de `dbd-map-tool`.
13. **Aperçu de l'overlay** : cadre et icône sans texte. Pas de filigrane « PREVIEW » : aucun moteur de rendu de texte n'est embarqué.
14. **`hotkeys.json`** : écrit de façon atomique (tmp + rename) et indenté. Le format est inchangé.
15. **Journal de débogage** :
    - il contient les 2 000 dernières lignes du backend en plus de celles de l'interface ;
    - les réglages y figurent via une liste blanche, et le token n'y apparaît jamais.
16. **Interface** : elle existe en français (par défaut) et en anglais. Upstream était en anglais seulement.
17. **Overlay hors jeu** : la map n'est dessinée que si le jeu tourne, c'est-à-dire si un processus `DeadByDaylight*` existe (sondé chaque seconde, jeu minimisé compris). Sinon elle est gardée et l'interface indique qu'elle attend le jeu.
    - l'aperçu des réglages et le mode glisser l'affichent quand même ;
    - la fenêtre OBS et le lobby ne sont pas concernés ;
    - fermer le jeu retire la map posée par la détection, sans prévenir le lobby : la partie est finie pour ce joueur seulement.

    Upstream affichait l'overlay en permanence.

### Détection et OCR

18. **Conversion en gris** : elle reproduit les tables libvips au lieu de la formule fermée de la spec (voir `detection.md` §4.3, corrigée).
19. **ONNX Runtime** :
    - il est lié statiquement ;
    - `DirectML.dll` est chargé en différé ;
    - la session de détection est partagée entre groupes d'écritures ;
    - sur un modèle corrompu, seul ce modèle est supprimé.
20. **Écarts mineurs** : ils sont détaillés dans les rapports d'implémentation (`levenshtein` compté en caractères, quad dégénéré ignoré plutôt qu'en échec, etc.). Aucun ne change les verdicts sur les fixtures upstream.

## Vérification

- Tests portés un pour un depuis upstream : screen-state, machine à états, raccourci, matcher OCR, modules main.
- Fixtures réelles lues par le vrai moteur (`crates/ocr/tests/fixtures.rs`, `crates/ocr/tests/e2e_detector.rs`) :
  - fin de partie : 5 positifs et 8 négatifs ;
  - lobbies perso : 4 positifs et 6 négatifs ;
  - noms de map ;
  - scénario complet chargement → intro → fin.
- Le rendu de texte synthétique « CONTINUE / CONTINUED » n'est pas couvert de bout en bout, faute de moteur de texte ; il l'est par les tests unitaires du détecteur.
