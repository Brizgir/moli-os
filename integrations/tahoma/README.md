# Somfy TaHoma (volets, stores, portails)

Moli pilote ce que la box TaHoma ouvre et ferme : volets roulants, stores, portails, portes de
garage. Tout passe par l'**API locale officielle** de Somfy, sur la box elle-même : pas de cloud,
et les volets marchent sans internet.

## Brancher

1. **Mode développeur** (une fois) : dans l'appli **TaHoma by Somfy**, ouvrir les paramètres de la
   box et toucher **7 fois son numéro** (PIN, comme `2001-1234-5678`).
2. **Jeton** : dans le menu « Mode développeur » qui apparaît, créer un jeton. L'appli ne le montre
   qu'une fois : le copier tout de suite.
3. **Moli** : Système → carte **TaHoma (Somfy)** → coller le jeton. Le code est demandé ; le jeton
   part au coffre chiffré et ne réapparaît nulle part. Les volets arrivent en quelques secondes.
4. Donner sa **pièce** à chaque volet : la box ne la dit pas à Moli, et c'est la pièce qui fait
   jouer la garde des pièces protégées.

```toml
[[driver]]
id = "tahoma"
kind = "tahoma"
[driver.options]
# host = "192.168.1.x"            # seulement si l'annonce de la box n'atteint pas Moli
# gateway = "1234-5678-9012"      # seulement s'il y a plusieurs box
```

## Ce que Moli voit

| Point | Sens |
|---|---|
| `control` ✎ | `open`, `stop`, `close`, `my` (position favorite), selon ce que l'appareil propose |
| `percent_control` ✎ | ouverture en % : **100 = ouvert** (Somfy compte à l'envers). Store : 100 = sorti |
| `open` | ouvert ou fermé |
| `moving` | en mouvement |
| `battery`, `battery_low` | pour les volets qui les donnent (solaires, sur pile) |

Un volet **RTS** (ancienne radio, sans retour) n'a que ses boutons : personne ne sait où il est.
Lumières, prises et capteurs de la box ne sont pas repris.

## Prudence

- Un ordre accepté veut dire que la box l'a pris. Si le volet ne bouge pas ensuite (obstacle,
  hors de portée), la maison est prévenue.
- Portails et portes de garage : l'ordre demande l'accord d'une personne.
- Le certificat de la box est retenu au premier contact ; s'il change, Moli s'arrête et le dit.
- Non compatibles, d'après Somfy : la première TaHoma carrée et le Connectivity Kit.
