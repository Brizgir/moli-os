# Assistants vocaux : le pont Matter (`crates/moli-matter`)

« Alexa, allume l'entrée » : l'assistant de la maison commande les lampes, les prises et les
volets que Moli lui confie, par leur nom. Moli se présente à lui comme un pont
[Matter](https://csa-iot.org/all-solutions/matter/) sur le réseau local. Côté Moli : aucun compte,
aucun port ouvert vers Internet, aucun service extérieur. (L'assistant, lui, reconnaît la voix
chez son fabricant.)

## Mise en route

1. Système → « Parler à Alexa » → Activer (code de la maison demandé).
2. Choisir : cocher les appareils.
3. Associer Alexa : Moli affiche un code valable quinze minutes. Dans l'application Alexa :
   Appareils → + → Ajouter un appareil → Autre → Matter → code numérique.
4. L'application prévient que l'appareil n'est pas certifié : Moli porte l'identité de test de
   Matter (fabricant `0xFFF1`), il n'est pas un produit du commerce.

Il faut un Echo qui sert de contrôleur Matter, sur le même réseau que Moli. Les noms sont ceux de
Moli (32 octets au plus) ; un appareil renommé, retiré ou déplacé suit tout seul.

## Ce qui est confié, et ce qui ne l'est jamais

- Lampes (allumer, régler l'intensité), prises, volets (ouvrir, fermer, arrêter, position).
- Jamais une pièce protégée : l'appareil n'est pas proposé, et s'il y est déplacé il quitte le pont.
- Jamais un portail, un garage, une serrure ni une télévision.
- Une voix ne prouve l'identité de personne : chaque ordre passe par la garde comme celui d'un
  agent (origine `api`, acteur « Assistant vocal (Matter) » au journal).

## Fonctionnement

- Bibliothèque [`rs-matter`](https://crates.io/crates/rs-matter), sur un fil d'exécution à part ;
  un arrêt imprévu est dit dans la carte et le pont repart après 30 s.
- Réseau : UDP 5540 et mDNS (UDP 5353), sur l'interface de la route par défaut seulement (ni les
  conteneurs, ni l'accès distant). En conteneur, il faut le réseau de l'hôte.
- Un numéro (« endpoint ») par appareil, jamais redonné à un autre : l'assistant s'y fie.
- Juste après un ordre, Moli répond ce qui a été demandé (4 s pour une lampe, 60 s pour la cible
  d'un volet), puis ce que l'appareil dit : sinon l'assistant annonce qu'il ne répond pas.
- `data/matter.json` : allumé ou non, appareils cochés, numéros. Les clés de l'association et le
  code sont dans le coffre (`secrets.enc`, section `matter`), jamais dans un fichier en clair.
- « Oublier les assistants » efface les clés et change le code.
