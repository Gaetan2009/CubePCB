# CubePCB

Application desktop en Rust pour préparer et piloter une graveuse laser GRBL, conçue autour de la **Sculpfun iCube Pro Max 10 W** et de la fabrication de circuits imprimés. Le plateau par défaut est de **120 × 120 mm**.

## Démarrer sous Windows

1. Dans la [dernière release](https://github.com/Gaetan2009/CubePCB/releases/latest), télécharge l’archive `CubePCB-v…-windows-x64.zip` et décompresse le dossier.
2. Lance `CubePCB.exe`. Garde `defaults.json` et `presets.json` à côté de l’exécutable.
3. Branche la graveuse en USB ou sélectionne son port COM si tu utilises un port Bluetooth SPP. Clique sur **Détecter GRBL** si CubePCB ne la trouve pas au démarrage.

Pour le pilote USB, consulte le [guide iCube de Sculpfun](https://wiki.sculpfun.com/en/tutorials/icube/unbox). CubePCB vérifie la connexion en attendant une réponse GRBL sur le port série à 115 200 bauds.

En cas d’alarme de fin de course (`ALARM:1`), CubePCB interrompt le travail et bloque les déplacements. Dégage la course de la tête, puis clique sur **STOP / Reset** et sur l’icône **maison** pour refaire la prise d’origine. Après un Reset en mouvement (`ALARM:3`), attends que la maison se réactive. Vérifie le zéro de travail avant de relancer une gravure. En cas de coupure pendant l’envoi, le détail figure dans `cubepcb-debug.log`, qui est remis à zéro au lancement d’une gravure.

## Préparer une gravure

1. Importe une image **SVG, PNG, JPG ou BMP**. Les SVG gardent les dimensions déclarées dans le fichier, avec une conversion de 96 px par pouce pour les dimensions en pixels. Pour un trajet déjà généré, **Fichier → Importer un G-code** accepte les mouvements GRBL 2D XY, y compris les arcs XY et les coordonnées relatives.
2. Clique sur l’image pour afficher ses poignées. Déplace ou redimensionne l’image sur le plan, ou clique sur la cote à côté de **Plan de travail** pour saisir des dimensions et une position en millimètres.
3. Choisis le négatif, les miroirs et le mode de trajet. Les modes horizontal, vertical et croisé balayent les zones à graver. Le **Suivi de ligne** trace l’axe des traits et simplifie les segments pour réduire le nombre de commandes.
4. Ajuste la vitesse, le pas et les passes. Les puissances de gravure et du viseur sont exprimées en watts nominaux, calculés à partir de la consigne GRBL. Vérifie la puissance du module et la valeur de `$30` dans **Réglages → Plan et puissance du laser**.
5. Vérifie le repère de travail et le trajet avec le faisceau coupé avant le lancement. Utilise la protection et l’extraction prévues par le fabricant. Valide les paramètres matière sur une chute et garde la machine sous surveillance.

**Fichier → Enregistrer le projet** crée un fichier `.cubepcb` autonome contenant le dessin ou le G-code importé et les paramètres. **Exporter le G-code** enregistre le trajet séparément.

## Personnaliser les réglages

L’onglet **Paramètres** propose les thèmes sombre, clair, système et **Liquid Glass**. Ce dernier utilise une fenêtre à fond transparent pour laisser voir le bureau entre et à travers les panneaux. Le curseur **Opacité du verre** règle leur teinte. Windows 11 permet aussi de demander un [fond acrylique flouté](https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type). **Enregistrer les préférences** mémorise l’apparence, la taille de l’interface, la grille et les options de déplacement dans `defaults.json`.

Dans **Déplacement manuel**, les flèches déplacent la tête selon le pas indiqué sous le pavé. La maison lance la prise d’origine machine (`$H`). Le pas peut être mémorisé dans les réglages de démarrage.

| Fichier | Contenu | Modification |
| --- | --- | --- |
| `defaults.json` | Réglages chargés au démarrage, dont le plateau, le cadrage de l’image, la vitesse, les puissances et les paramètres de trajet | **Réglages → Réglages de démarrage → Enregistrer les réglages actuels par défaut** |
| `presets.json` | Profils matière, dont gravure et coupe du papier, carton, PMMA noir opaque, marquage inox et PCB peint | Duplique une entrée avec un nom distinct, enregistre en UTF-8, puis clique sur **Recharger presets.json** |

Dans `presets.json`, `power_w` est en watts nominaux, `feed_mm_min` en mm/min et `pitch_mm` en millimètres. Les valeurs de `hatch` disponibles sont `Horizontal`, `Vertical`, `Cross` et `Follow`. Pour choisir un matériau compatible avec la diode, consulte le [guide matière de Sculpfun](https://www.sculpfun.com/blogs/blog/settings-guide).

## Compiler les sources

Décompresse l’archive `CubePCB-v…-sources.zip` ou clone le dépôt. Installe Rust stable et, sous Windows, les outils de compilation C++ pour MSVC. Place-toi dans le dossier qui contient `Cargo.toml` et lance ces commandes.

```sh
cargo run --locked
cargo build --release --locked
```

Sous Windows, le second exécutable est produit dans `target/release/cubepcb.exe`. Copie les deux fichiers JSON à côté de lui pour le distribuer. Sous Linux, la compilation peut nécessiter les bibliothèques système requises par la fenêtre eframe et par `libudev`, ainsi que l’accès au port série.

## Périmètre

- L’application communique par USB série ou via un port série Bluetooth SPP. Le Bluetooth BLE GATT n’est pas pris en charge.
- L’import G-code est limité au plan XY. Les commandes Z, les décalages de repère et les trajets hors du plateau sont refusés.
- CubePCB n’importe pas les Gerber. L’épaisseur de matière est mémorisée à titre indicatif et le calcul de surépaisseur reste à implémenter.

Licence [MIT](LICENSE).
