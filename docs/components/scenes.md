# Scènes et rythme de la journée (`crates/moli-scenes`)

Une **scène** remet les lumières de plusieurs pièces comme une personne les a réglées un jour :
on règle les lampes, on enregistre, un appui les retrouve. Le **rythme** donne aux lampes choisies
le blanc et l'intensité de l'heure : vif le matin, chaud et doux le soir.

Repris de `rudy-io/moli-os` (#186) ; ici les scènes se font depuis le tableau de bord et vivent
dans `data/scenes.json`, sans toucher à `moli.toml`.

## Au quotidien

- Accueil → carte Lumières → **Scènes** : un bouton par scène, celle en place est marquée.
- **Gérer** (code de la maison demandé) : enregistrer les lumières telles qu'elles sont, choisir
  l'icône et les pièces, reprendre les lumières de maintenant dans une scène, en supprimer une ;
  choisir les pièces qui suivent la journée.

## L'appareil `scenes:maison`

Il apparaît avec la première scène et part avec la dernière. Une page, un automatisme, un agent ou
la voix le commandent comme les autres :

| Point | Valeurs | Effet |
|---|---|---|
| `scene` | `none` ou l'id d'une scène | met les lumières en place ; `none` : elles restent, seul le nom part |
| `order` | `next`, `previous` | la scène suivante ou précédente (un bouton mural) |
| `rhythm` | oui / non, s'il y a un rythme | les lampes suivent la journée |

L'id d'une scène vient de son premier nom et ne change plus : les automatismes le visent.

## Règles

- **Jamais une pièce protégée** : une lampe qui s'y trouve ne peut pas être enregistrée, et si elle
  y est déplacée plus tard la scène la laisse tranquille. N'importe qui peut demander une scène,
  une voix aussi.
- Une lampe que la scène ne nomme pas reste comme elle est.
- La scène est finie quand toutes les lampes qu'elle allume sont éteintes.
- Le rythme ne s'applique qu'à une lampe que l'on **allume**, hors d'une scène ; il la suit ensuite
  toutes les dix minutes. Une lampe réglée à la main garde ce réglage jusqu'à son extinction.
- Un fichier `scenes.json` illisible est signalé au démarrage et n'est jamais réécrit.

API : [api.md](api.md) (`/api/scenes`, `/api/rhythm`).
