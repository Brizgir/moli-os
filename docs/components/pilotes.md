# Les pilotes

Un pilote relie un système extérieur (pont Zigbee, box, caméra, télé…) au hub. Chaque
pilote est une crate `crates/moli-<nom>` et un paquet du catalogue `integrations/<kind>/`
(manifeste, onboarding, fixtures : voir [profils.md](profils.md#le-catalogue-dintégrations)).
Les appareils HTTP simples n'ont pas besoin de pilote : ils passent par un
[profil déclaratif](profils.md).

## Comment un pilote marche

### Le contrat (`crates/moli-runtime/src/driver.rs`)

```rust
pub trait Driver: Send + Sync + 'static {
    fn kind(&self) -> &'static str;
    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>>;
}
```

`run` est censé tourner pour toujours. S'il rend la main (`Ok` ou `Err`) ou panique, le
superviseur (`crates/moli-runtime/src/supervisor.rs`) le relance :

- attente de 1 s, doublée à chaque échec, plafonnée à 60 s ;
- remise à 1 s si l'exécution précédente a duré au moins 60 s ;
- statut public : `starting`, `running`, `waiting{reason}`, `backoff{error, retry_in_ms}`, `stopped` ;
- à chaque échec, la file de commandes est **vidée** (chaque ordre en attente reçoit le refus
  `driver restarting`) et les appareils de l'instance passent **hors ligne** : rien ne part
  plus tard par surprise, et un automatisme ne raisonne pas sur des valeurs périmées.

### `DriverCtx` : ce qu'un pilote peut faire

Le contexte est limité à **sa** instance : un appareil d'une autre instance est refusé.

| Méthode | Rôle |
|---|---|
| `instance()`, `device_id(native)` | identité de l'instance, fabrique `<instance>:<native>` |
| `upsert_device(Device)` / `remove_device(id)` / `devices()` | publier, retirer, lister ses appareils |
| `set_state(device, key, value)` | enregistrer une valeur ; diffusée seulement si elle change ; clé inconnue ignorée |
| `pulse_state(...)` | idem mais toujours diffusée (appui de bouton : deux appuis = deux événements) |
| `set_availability(device, online)` | en ligne / hors ligne |
| `next_command()` | prochaine commande (annulable) ; `None` à l'arrêt |
| `ready()` / `wait_for(reason)` | « opérationnel » / « bloqué sur une action humaine » (affiché partout) |
| `secret(name)`, `store_secret`, `forget_secret`, `can_store_secrets()`, `secrets_problem()` | coffre chiffré, rangé par instance |
| `provide_snapshots(device, source)` | l'appareil sait produire une image à la demande (caméras) |
| `cancelled()` | se résout à l'arrêt du système |

**Commandes.** Le hub valide avant le pilote : point existant, `access.write`, valeur
conforme au `kind`. Puis il pose un `CommandRequest { point, device, key, value }` dans une
file de 64 par instance (pleine : `Busy`). Le pilote répond `reply(Ok|Err)` dès que l'ordre
est remis à l'appareil. Le hub attend 5 s au plus ; chaque ordre porte cette **échéance**
(`CommandRequest::deadline`) : `next_command()` refuse lui-même (`expired`) un ordre que
personne n'attend plus, il n'atteint jamais le pilote (une lampe de chambre allumée des
heures après « échec », c'est pire qu'un refus). La confirmation arrive ensuite comme une
mise à jour d'état normale (Sonos et Tapo publient la valeur dès le succès).

**Images.** Une caméra déclare une `SnapshotSource` (`crates/moli-runtime/src/media.rs`).
Le hub l'appelle quand une surface demande une image : rien n'est récupéré pour rien.

### Identité et étiquettes

- `DeviceId` = `<instance>:<identifiant natif stable>` (adresse IEEE, UUID, numéro de série,
  MAC…). **Jamais dérivé d'un nom.** Un `/` dans l'identifiant natif devient `_`
  (`/` sépare l'appareil de la clé dans un `PointId` = `<device>/<clé>`).
- L'id d'instance (`[[driver]] id`) préfixe tous ses appareils **et** range ses secrets
  (`<instance>/<nom>`) : ne jamais le renommer.
- `native_name` et `native_room` sont des suggestions du système d'origine. Le nom et la
  pièce choisis par l'humain sont des **étiquettes** (`data/labels.toml`), qui gagnent
  toujours et ne changent jamais une identité.

### Déclarer un pilote (`crates/moli-os/src/config.rs`, `main.rs`)

```toml
[[driver]]
id = "enceinte"         # non vide, sans ':' ni '/', unique ; réservés : core, assistant, automations
kind = "sonos"          # z2m, hue, tuya, tahoma, reolink, sonos, philips, androidtv, hisense, orange, frigate, bambu, tapo, igd, helpers, ecowitt, profile
# enabled = false       # désactive l'instance sans la supprimer

[driver.options]        # s'applique au [[driver]] qui précède ; clés inconnues refusées
host = "192.168.1.x"
```

`moli-os check-config` construit chaque pilote (donc valide ses options) sans le lancer.
Les `kind` connus sont la liste `KINDS` à côté de `build_driver` (`crates/moli-os/src/main.rs`) :
un `kind` absent de la liste est inconnu, et un test vérifie que chacun est bien construit.
Ajouter un pilote = une crate, une branche du `match`, une entrée de `KINDS` et un paquet
`integrations/<kind>/` (le test `the_catalogue_describes_every_driver_and_built_in_profile`
l'exige).

### Secrets

- Coffre chiffré `data/secrets.enc` (ChaCha20-Poly1305). La clé maître vient uniquement de
  l'environnement : `MOLI_MASTER_KEY_FILE` (de préférence) ou `MOLI_MASTER_KEY`
  (fournie par un gestionnaire de secrets). Détails : [coeur.md](coeur.md).
- Un humain y range une valeur par un tube, jamais au clavier :
  `printf %s "$V" | moli-os secrets set <instance> <nom>` ; `moli-os secrets forget <instance> <nom>`.
  Redémarrer moli-os ensuite (les pilotes lisent leurs secrets au démarrage).
- Seuls `z2m` (`password_env`) et, en option, `hue` (`app_key_env`) lisent un secret dans une
  variable d'environnement ; la config ne contient que le **nom** de la variable.
- Aucune surface ne sert jamais un secret.
- Un compte cloud que la personne connecte depuis le tableau de bord (Ring) : un jeton fait sur
  son ordinateur (jamais un mot de passe : il ne transite pas par Moli) arrive au pilote par un
  point d'écriture de sémantique `Semantic::Secret` (personne seulement, jamais journalisé ni
  gardé, voir [coeur.md](coeur.md)) ; le pilote ne range que le jeton que le service lui rend.

## Briques réseau partagées : `moli-net`

`crates/moli-net/src/lib.rs`, `upnp.rs`, `mdns.rs`, `legacy.rs`.

| Brique | Usage |
|---|---|
| `PinnedHttps` | HTTPS vers un appareil du LAN au certificat auto-signé : empreinte SHA-256 **épinglée au premier contact** (TOFU), puis exigée. Construit sans empreinte, l'objet adopte celle de la première poignée de main (sous un seul verrou) et refuse ensuite toute autre (`PIN_MISMATCH`) ; une empreinte fournie est normalisée (minuscules, sans `:`) ; `pinned_fingerprint()` la donne. Délai 4 s par étape, keepalive TCP (60 s / 15 s), une connexion réutilisée avec un seul nouvel essai pour les requêtes rejouables. `send_once` (connexion, appui de touche : jamais rejoué), `send_slow` (caméra sur batterie), `stream` (SSE), `handshake` (épingle avant tout envoi de secret : le pilote stocke l'empreinte, puis construit l'objet qui porte le secret). En-tête `Host` **avec le port** sauf 443. **Corps bornés** : 4 Mio (`MAX_BODY`), 16 Mio pour `send_slow` (`MAX_SLOW_BODY`, images) ; au-delà, erreur `body too large`, jamais rejouée. `stream` n'a pas de fin par nature : l'appelant borne ce qu'il accumule. |
| `PinnedTls` | même épinglage pour un autre transport TLS (MQTT de Bambu) |
| `legacy.rs` | webpki ne sait pas lire un certificat **X.509 v1** (station Reolink). Le certificat est accepté sur son empreinte ; la signature de la poignée de main est vérifiée à la main avec la clé RSA, P-256 ou P-384 extraite du DER. |
| `public_tls()` | TLS vérifié contre les autorités publiques (liste Mozilla embarquée : l'image n'a pas de magasin système) |
| `plain()` / `plain_with_headers()` | HTTP en clair, une connexion par requête (UPnP, API JSON locales), corps borné à 4 Mio |
| `web(host, port, tls, req, limit, max_body)` + `WebUrl::parse` | une requête vers une API web, délai global et taille de réponse bornés ; `WebUrl` n'accepte que `http(s)://` et refuse `user@host`. Utilisé par l'assistant et les webhooks des automatismes. |
| `upnp` | `discover` (SSDP `M-SEARCH` vers 239.255.255.250:1900), `fetch` (description), `soap` (action), `control_url`, lecture XML minimale par nom de balise |
| `mdns` | `browse(types, attente)` : **une** question PTR (DNS-SD) au groupe mDNS depuis un port ordinaire, réponses en unicast (RFC 6762 § 6.7) : rien n'écoute sur 5353, rien ne reste ouvert. Un service n'est gardé que d'une adresse IPv4 privée, et seulement si son adresse (enregistrement A) est celle qui a répondu. Noms et TXT filtrés et bornés (64 caractères, 16 entrées) ; pointeurs de compression seulement vers l'arrière, 16 au plus. |

En cas d'empreinte différente, l'erreur contient `PIN_MISMATCH` : les pilotes passent alors
en `waiting` avec la commande `moli-os secrets forget <instance> cert` (ou `cert_sha256`).

## `z2m` : Zigbee via Zigbee2MQTT (`crates/moli-z2m`)

- **Couvre** : tous les appareils Zigbee que Zigbee2MQTT sait décrire (~4 000), sans code par marque.
- **Protocole** : MQTT local (1883 par défaut), abonnement à `{base}/#`. Commandes publiées sur `{base}/{friendly_name}/set`.
- **Configuration** :

```toml
[[driver]]
id = "z2m"
kind = "z2m"
[driver.options]
host = "127.0.0.1"          # défaut
port = 1883                 # défaut
base_topic = "zigbee2mqtt"  # défaut
# username = "moli-os"
# password_env = "MOLI_Z2M_PASSWORD"   # NOM de la variable, jamais le mot de passe
# client_id = "…"                      # défaut : moli-os-<instance>
```

- **Secrets** : mot de passe MQTT éventuel dans la variable d'environnement nommée par `password_env`.
- **Points** : construits depuis les `exposes` du message retenu `bridge/devices` (`src/catalog.rs`). Clé = propriété Z2M ; les composites sont aplatis (`color.x`). Écriture si le bit `set` de Z2M est présent, **sauf** membres d'un composite (Z2M refuse un membre seul). Une exposition de catégorie `config` a la sémantique `config`. Les énumérations numériques sont exposées en texte et reconverties en nombre à l'envoi.
- **Couleur** : un composite de couleur (`color_xy` : `x`, `y` ; `color_hs` : `hue`, `saturation`) devient aussi un point `color` en `#rrggbb`, **inscriptible**, comme chez HA : lu depuis xy (D65 large gamut, `moli_core::color`) ou teinte/saturation (`hs_to_hex`, le `color_hs_to_RGB` de HA), écrit `{"color": {"hex": …}}` (Zigbee2MQTT l'adapte à la lampe). Les ambiances, les luminaires, l'assistant et le dashboard colorent ainsi les ampoules Zigbee comme les Hue.
- **Identité** : adresse IEEE. Le `friendly_name` ne sert qu'au routage des sujets.
- **Découverte** : chaque nouveau `bridge/devices` recharge le catalogue (appareils disparus retirés ; coordinateur et appareils désactivés exclus). Disponibilité via `<nom>/availability` (`{"state":"online"}` ou `online`).
- **Pièges** : Z2M ne rejoue pas les états aux nouveaux abonnés. Les appareils sur secteur (routeurs) sont donc interrogés une fois par exécution via `/get`, un toutes les 500 ms pour ne pas saturer le réseau ; les appareils endormis restent couverts par le cache d'état du hub. Taille de paquet portée à 4 Mio (`bridge/devices` grossit avec le réseau). Les propres `/set` et `/get` de Moli reviennent par `#` : ignorés. Une commande reçue avant que le broker ait accepté la connexion (`ConnAck`) est **refusée** (`broker injoignable`) au lieu d'être acquittée puis perdue ; toute erreur de connexion termine l'exécution (le superviseur vide la file et reconnecte).
- **Tests** : `src/catalog.rs` sur des fixtures réelles `integrations/z2m/fixtures/bridge_devices.json` (7 appareils) et `state.json` : typage, décodage, encodage des commandes, composites, lectures à la demande.

## `hue` : Philips Hue (`crates/moli-hue`)

- **Couvre** : lumières, interrupteurs (boutons), détecteurs (mouvement, température, luminosité, contact), batteries, pièces et zones Hue.
- **Protocole** : HTTPS CLIP v2 local (443), certificat épinglé. Chargement complet `GET /clip/v2/resource`, puis flux d'événements SSE `/eventstream/clip/v2`. Commandes en `PUT /clip/v2/resource/light/<id>` (ou `grouped_light/<id>`).
- **Configuration** :

```toml
[[driver]]
id = "hue"
kind = "hue"
[driver.options]
host = "192.168.1.x"
# app_key_env = "MOLI_HUE_KEY"   # optionnel : clé fournie par l'environnement au lieu de l'appairage
# cert_sha256 = "…"              # optionnel : empreinte du pont si le coffre est indisponible
```

- **Secrets** (instance) : `app_key`, `client_key`, `cert_sha256` et `app_key_cert_sha256` (l'empreinte sous laquelle la clé a été donnée), écrits par le pilote lui-même lors de l'appairage. Il faut donc une clé maître. **La clé est liée à son certificat** : empreinte oubliée (après un « certificat changé »), la clé est oubliée aussi, avant tout contact, et l'appairage recommence ; une clé donnée sous une autre empreinte n'est jamais envoyée. Une clé enregistrée avant ce changement est adoptée si l'empreinte en place est celle enregistrée avec elle (pas de nouvel appui) ; sinon elle est oubliée. Tant qu'une clé `app_key_env` est présente, la clé du coffre n'est ni lue, ni liée, ni oubliée : le tri se fait au premier démarrage sans elle. Avec `app_key_env`, la clé ne peut pas être oubliée : renseigner `cert_sha256`.
- **Appairage** : statut `waiting` « Appuie sur le bouton du pont Hue » ; le pilote redemande toutes les 2 s (erreur Hue 101) jusqu'à l'appui. L'empreinte est stockée **avant** la clé, sur tous les chemins : sans empreinte connue (ni coffre, ni `cert_sha256`), poignée de main nue et `cert_sha256` stocké avant l'appairage comme avant l'usage d'une clé `app_key_env`. Clé révoquée (401/403) : la clé est oubliée et l'appairage recommence (sauf clé venue de `app_key_env` : `waiting`).
- **Points** : appareil Moli = `device` Hue, points issus de ses services. Lumière : `on`, `brightness` (%), `color_temp` (mired), `color` (« #rrggbb », envoyé au pont en CIE xy, `moli_core::color`) **écrivables** ; `color.x`, `color.y` en lecture (historique). En mode couleur le pont rend `mirek: null` : `color_temp` vaut alors `null`. `effect` (enum, écrivable) sur les ampoules qui ont des animations (gen 3 : `fire`, `candle`, `prism`, `sparkle`, `underwater`, `cosmos`…, `no_effect` pour arrêter). `button<N>` (enum des événements, en `pulse`), `battery`, `motion`, `temperature`, `illuminance` (lux, converti depuis `10000·log10(lux)+1`), `contact`. Un second service du même type est préfixé (`light2.on`). Disponibilité via `zigbee_connectivity`.
- **Pièces et zones** : publiées comme appareils avec `on` et `brightness`. **Pièces écrivables**, **zones en lecture seule** (une zone peut chevaucher une chambre protégée). Les `members` permettent à la garde de vérifier la pièce de chaque lampe.
- **Identité** : UUID du `device` Hue (ou de la pièce/zone). Le pont lui-même n'est pas publié.
- **Pièges** : un renommage ou un changement de pièce/zone déclenche un rechargement complet. Flux muet 10 min : réouverture et rechargement. Un message SSE (ou une ligne) qui dépasse 1 Mio sans fin : flux fermé, rouvert et rechargement complet. Les commandes tournent à côté du flux avec un budget de 4,5 s (sous les 5 s du hub). Le message « certificat changé » montre l'empreinte épinglée et celle présentée, et donne la commande `secrets forget <instance> cert_sha256` avec l'identifiant réel de l'instance (la clé part avec l'empreinte). Avec `app_key_env` configuré (même si la variable manque) ou une empreinte de la configuration, il ne conseille pas d'oublier l'empreinte : il dit de refaire la clé, ou de changer `cert_sha256` (les empreintes complètes sont dans le journal). `Bridge` n'affiche jamais la clé en `Debug`.
- **Tests** : `src/model.rs` sur `integrations/hue/fixtures/resources.json` (pont réel) : pièces commandables, zones jamais, boutons, capteurs, événements partiels, encodage ; `src/bridge.rs` : parseur SSE découpé en morceaux, plafond de 1 Mio (ligne sans fin, `data:` sans ligne vide).

## `tuya` : Tuya Wi-Fi en local (`crates/moli-tuya`)

- **Couvre** : interrupteurs, prises, volets et tout appareil Tuya Wi-Fi joignable directement. **Par le cloud** (`src/cloud.rs`, lecture seule), quand les clés du projet cloud du foyer sont là : les capteurs **sur pile** sans adresse (catégories `mcs` porte, `sj` fuite, `ywbj` fumée, `pir`, `wsdcg`, `rqbj`, `cobj`, `sos`), qui ne parlent jamais sur le réseau local, et les **sous-appareils derrière une passerelle** Tuya. Mêmes identifiants Moli qu'en local (historique, étiquettes, portes de l'Accueil inchangés).
- **Cloud** : clés dans `/run/secrets/tuya-cloud` (Access ID puis Access Secret, une ligne chacun ; écrit par le lanceur du conteneur depuis un gestionnaire de secrets ; vide = pas de cloud), **ou** données par une personne dans Système → « Cloud Tuya » (code demandé, `PUT /api/integrations/tuya-cloud`), rangées chiffrées dans le coffre de Moli (`tuya/cloud_access_id`, `tuya/cloud_access_secret`), jamais renvoyées ; sans clés au démarrage, le pilote regarde toutes les 20 s et redémarre quand elles arrivent. Mise en place conseillée : un projet cloud Tuya, les appareils liés **un par un** en lecture (capteurs sur pile, sous-appareils des passerelles, passerelles), les prises restant locales (quota de messages) ; règle de messages de production : `devicePropertyMessage`, `deviceOnline`, `deviceOffline`, chiffrement AES-GCM. Région `cloud_region` (`eu` = Central Europe, défaut ; `eu-west`, `us`, `us-east`, `in`, `cn`). OpenAPI signée (HMAC-SHA256 : `client_id` + jeton + `t` + `nonce` + méthode, empreinte du corps, chemin) : jeton renouvelé 5 min avant ses 2 h, états `iot-03/devices/status` (20 par appel) et présence au démarrage puis **toutes les 30 min**. En direct : **service de messages** (Pulsar sur websocket `wss://mqe…:8285`, mot de passe `md5(id + md5(secret))[8..24]`, chaque message acquitté), contenu chiffré avec `secret[8..24]` (AES-128-ECB, ou AES-128-GCM quand la propriété `em` vaut `aes_gcm`), messages d'état (`devId` + `status`) et métier (`bizCode` `online` / `offline` / propriétés). Quota de l'essai gratuit : ~1 500 appels par mois sur 26 000. Commandes refusées (« lecture seule : vu par le cloud »).
- **Protocole** : 100 % local après import. TCP **6668** par appareil, connexion gardée ouverte. Versions **3.3** (trames `0x55AA`, CRC32, AES-128-ECB), **3.4** (HMAC-SHA256, clé de session négociée), **3.5** (trames `0x6699`, AES-128-GCM, même négociation). « 3.2 » est traité comme 3.3 ; **3.1 n'est pas géré**.
- **Configuration** :

```toml
[[driver]]
id = "tuya"
kind = "tuya"
[driver.options]
# devices_file = "/data/tuya.json" # défaut : tuya.json dans server.data_dir (là où l'import écrit)
# discovery = true                 # défaut : écoute des diffusions UDP
```

- **Secrets** : une clé locale par appareil, `key-<device_id>` (16 caractères), rangée par l'import.
- **Import** (une fois, puis à chaque nouvel appareil) : `tools/home-assistant/tuya-export.py` tourne **dans le conteneur Home Assistant** et lit, via le compte Tuya déjà lié à HA, la liste des appareils, leurs DP et leurs clés locales.

```sh
docker exec -i homeassistant python3 - --summary < tuya-export.py      # contrôle, sans secret
docker exec -i homeassistant python3 - < tuya-export.py \
  | docker exec -i moli-os /moli-os tuya import                        # clés jamais affichées
```

  Le script ne rafraîchit jamais le jeton de HA (cela révoquerait celui de HA) et refuse de tourner s'il expire dans moins de 15 min. `moli-os tuya import [--instance tuya] [--devices-file …]` refuse un terminal, range les clés dans le coffre et écrit `tuya.json` **sans clé**. Les champs `ip`, `version` et `room` modifiés à la main sont conservés. Redémarrer ensuite.
- **`tuya.json`** : `id`, `name`, `category`, `product`, `ip`, `version` (`"3.3"`, `"3.4"`, `"3.5"`), `room`, `gateway`, `dps[]` (`id`, `code`, `type`, `writable`, `unit`, `scale`, `min`, `max`, `step`, `range`).
- **Diffuseurs** (catégories `xxj`, `jsq`, ex. ASAKUKI) : le cloud décrit mal leurs DP propres (au-delà de 100, chaînes en lecture seule sans valeurs). Au chargement, le pilote complète ceux qu'il ne décrit pas, d'après ce que l'appareil a répondu : `mist_mode` `off`/`small`/`big`, `countdown` `0`/`1`/`2`/`3` (sans, 1 h, 3 h, 6 h ; `countdown_left` en minutes), `light_scene` `1`/`2`/`3` (dégradé, couleur fixe, veilleuse), `bright_value` 0–255 (intensité hors couleur), `colour_data` `rrggbbhhhhssvv` (14 caractères hexadécimaux vérifiés ; `vv` 0–100). `tuya.json` n'est pas réécrit pour cela. L'interface en fait une carte dans la pièce (`DiffuserCard`). **Fin du minuteur** : quand son minuteur arrive à zéro, l'appareil éteint seulement sa lumière (`switch_led` false, `countdown` « 0 », `countdown_left` 0) et laisse la brume en route (`switch`, `mist_mode` inchangés), alors que l'appli promet l'arrêt. Le pilote finit le travail : sur un rapport spontané de l'appareil (jamais la réponse à une requête ou à un ordre) où `countdown_left` passe de > 0 à 0 avec `countdown` à « 0 », il envoie `switch` false, dit dans le journal comme un ordre du pilote (`origin = "driver"`), sans LLM ni automatisme. Un minuteur que Moli vient d'écrire (annulation par une personne : `countdown` « 0 ») n'est pas une fin : le diffuseur continue. Seuls les appareils avec `mist_mode`, `switch`, `countdown` et `countdown_left` sont concernés.
- **Points** : clé = code du DP (`switch_1`, `cur_power`). Booléen → binaire ; entier → numérique divisé par `10^scale` ; enum → enum ; texte → texte ; `Json`, `Raw`, `Bitmap` ignorés. Unités : `mA` affiché en A, `℃` en °C, `度` en kWh. Écrivable si `writable` **et** type booléen, entier ou enum (jamais le texte libre). À l'envoi, un entier est arrondi au pas de l'appareil (si `step` > 1).
- **Découverte** : écoute UDP **6666, 6667** (jusqu'à 3.3) et **7000** (3.4+), sockets partagées (`SO_REUSEPORT`) avec localtuya de HA. L'adresse retenue est celle d'où vient la diffusion (pas le champ `ip` qu'elle annonce), l'appareil est reconnu par son `gwId`. Un appareil avec `ip` **et** `version` dans le fichier garde son adresse tant qu'il répond ; **hors ligne** (adresse changée par la box, DHCP), une diffusion de son `gwId` venue d'ailleurs est vérifiée avec **sa clé locale** à cette adresse (la même preuve que la recherche par clé) avant d'être prise, dans la version du fichier ; au plus une vérification par minute et par paire appareil/adresse. **Nouvelle adresse retenue** : dès que l'appareil a prouvé sa clé ailleurs que là où `tuya.json` le met (3.4/3.5 : négociation ; 3.3 : premier message déchiffré), elle est inscrite au journal (« retrouvé à une nouvelle adresse ») et écrite dans `tuya.json` (seul le champ `ip` change, fichier temporaire puis renommage ; jamais une adresse ajoutée à un appareil qui n'en avait pas) ; si l'écriture échoue, l'adresse sert jusqu'au prochain démarrage. Sans `ip`, version par défaut 3.3. Une diffusion (n'importe qui peut en envoyer) ne fait jamais redescendre la version : quand le fichier dit 3.4/3.5, ou après une session 3.4/3.5 négociée (preuve que l'appareil a sa clé, gardée en mémoire jusqu'au redémarrage), seule l'adresse suit, et une version plus ancienne annoncée est dite une fois dans le journal.
- **Recherche par clé** (`src/seek.rs`, `seek = true` par défaut) : quand HA tourne sur la même machine, il tient 6666/6667 sous un autre utilisateur, donc `SO_REUSEPORT` ne partage rien et la découverte n'entend rien. Pour chaque appareil sans `ip`, Moli cherche qui écoute sur 6668 dans le /24 des appareils connus (adresses déjà prises exclues), puis demande à chaque adresse, avec la clé de l'appareil : en 3.3 un état chiffré par cette clé (`dps` lisible), en 3.4/3.5 la preuve de la négociation. Seule la bonne clé ouvre la conversation : aucune adresse n'est devinée. Au démarrage puis toutes les 15 min pour ceux qui manquent ; une paire adresse/appareil déjà essayée n'est jamais redemandée. Les capteurs Wi-Fi sur pile (portes `mcs`) n'écoutent jamais : jamais trouvés, c'est normal (ils ne parlent qu'au cloud).
- **Pièges** : heartbeat toutes les 10 s, connexion jugée morte après 35 s de silence, reconnexion avec attente jusqu'à 5 min ; un ordre donné pendant cette attente relance aussitôt la connexion et part dès qu'elle tient (refusé « injoignable » seulement si l'appareil ne répond toujours pas, ou s'il n'a aucune adresse). Les prises ne publient la puissance que sur demande : DP 18/19/20 redemandés toutes les 30 s. Un ordre de plus de 5 s n'est jamais envoyé (« un radiateur allumé des heures plus tard est pire qu'un refus ») ; un ordre non acquitté en 5 s est signalé. Appareil sans clé : ignoré avec un avertissement (relancer l'import).
- **Tests** : `src/protocol.rs` vérifié **octet par octet** contre pytuya (localtuya) pour les trois versions, négociation contre un appareil simulé, trames tronquées ou altérées ; `src/model.rs` (unités, échelle, écriture) ; `src/lib.rs` (fusion d'import sans clé dans le fichier) ; `src/device.rs` (jamais une version plus ancienne que celle prouvée ou que celle du fichier ; une adresse prouvée ailleurs que dans le fichier signalée une fois ; fin de minuteur d'un diffuseur sur trames fictives : arrêt envoyé, rien après une annulation par Moli ni sans `mist_mode`, et l'ordre `switch` false vu sur le fil face à un appareil simulé) ; adresse changée, avec des annonces fictives (`src/lib.rs`) : appareil reconnu par son `gwId` à l'adresse d'émission, appareil épinglé suivi seulement hors ligne et seulement si sa clé répond (un imposteur sans la clé n'est pas pris), `tuya.json` réécrit sans toucher au reste.

## `tahoma` : volets Somfy TaHoma (`crates/moli-tahoma`)

- **Couvre** : tout ce que la box ouvre et ferme (volets, stores, portails, portes de garage),
  reconnu aux commandes déclarées (`open`/`close` ou `deploy`/`undeploy`), pas au modèle. Le reste
  (lumières, capteurs, la box) est ignoré.
- **Protocole** : API locale officielle de Somfy (« mode développeur »), HTTPS 8443,
  `/enduser-mobile-web/1/enduserAPI`, jeton de l'appli TaHoma en `Bearer`. `GET /setup` au départ et
  toutes les 15 min, `POST /events/register` puis `/events/{id}/fetch` chaque seconde pendant un
  mouvement, toutes les 2 s sinon (Somfy demande une fois par seconde au plus) ; ordres par
  `POST /exec/apply`.
- **Découverte** : `_kizboxdev._tcp` n'est annoncé que mode développeur allumé ; `_kizbox._tcp` seul
  = box trouvée mais fermée, le statut dit quoi faire. L'adresse est redemandée à chaque départ.
- **Secrets** : `token` (carte Système, `PUT /api/integrations/tahoma-token`), `cert_sha256` (épinglé
  au premier contact, avant tout envoi du jeton). Jeton refusé (`401`) : le pilote en attend un autre.
- **Points** : `control`, `percent_control` (100 = ouvert ; la `ClosureState` de Somfy est inversée),
  `open`, `moving`, `battery`, `battery_low`. Portails et garages : sens `control`, accord demandé.
- **Pièges** : un `execId` n'est pas un mouvement réussi ; un `ExecutionStateChangedEvent` `FAILED`
  sur un ordre de Moli devient un avis à la maison. L'API locale ne donne pas les pièces. Un
  volet RTS n'a aucun état. Un `POST` sans
  corps doit dire sa longueur (`Content-Length: 0`), sinon `411` : absent de la spécification, vu sur
  une vraie box. Un relevé refusé dès l'inscription n'est réessayé qu'une fois par minute.

## `reolink` : caméras Reolink (`crates/moli-reolink`)

- **Couvre** : caméras et sonnette derrière un Home Hub (ou une caméra / un NVR seul). **Lecture seule** + images. Un canal hors ligne est gardé s'il a un nom **ou** l'identifiant d'une caméra (une caméra sur pile endormie) ; seul un emplacement vide est ignoré. Au premier inventaire, chaque canal est décrit dans le journal (`reolink channel` : en ligne, endormi, nommé, caméra), pour expliquer une caméra absente.
- **Protocole** : API HTTPS locale (443 par défaut), `POST /api.cgi?cmd=…` en lots JSON. Événements interrogés **chaque seconde** sur une connexion gardée ; liste des canaux rafraîchie toutes les 5 min.
- **Configuration** :

```toml
[[driver]]
id = "reolink"
kind = "reolink"
[driver.options]
host = "192.168.1.x"
# port = 443
```

- **Secrets** : `username`, `password` posés par l'humain (`moli-os secrets set reolink username`, puis `password`), et `cert` (empreinte) écrit par le pilote.
- **Points** (binaires, par canal, selon ce que le canal annonce) : `motion`, `person`, `vehicle`, `animal`, `package`, `doorbell`. Images JPEG via `cmd=Snap`.
- **Identité** : UID de la caméra (stable même si elle change de canal) ; à défaut `ch<N>` (numéro de canal, moins stable).
- **Pièges** : le certificat est épinglé par une poignée de main nue **avant** tout envoi d'identifiants ; c'est un **X.509 v1**, vérifié à la main par `moli-net`. Une seule session (jeton) est gardée même à travers les redémarrages du pilote : les stations limitent les sessions simultanées. Codes `-6`/`-7` : nouvelle connexion. Le jeton voyage dans l'URL : aucune erreur ne cite l'URL. Une caméra sur batterie peut mettre ~10 s à se réveiller (14 s accordées à l'image). Station injoignable : toutes les détections passent à `null` (jamais de « personne vue » périmée).
- **Tests** : `src/lib.rs` (événements lus aux deux niveaux `md`/`visitor` et `ai`, erreurs par commande, jeton masqué au débogage) ; `crates/moli-net/src/legacy.rs` sur le certificat public réel du Home Hub (`integrations/reolink/fixtures/home-hub-cert.b64`).

## `ring` : sonnettes et carillons Ring (`crates/moli-ring`)

- **Couvre** : les sonnettes, caméras (`stickup_cams`) et carillons d'un compte Ring : événements,
  santé, la dernière image de chaque caméra à la demande, et le mode du lieu (« Modes » de
  l'appli : `disarmed`, `home`, `away`), que Moli écrit, comme le projecteur, la sirène et la
  détection de mouvement d'une caméra. Interface **non
  officielle** (celle de l'appli Android), le seul chemin : un appareil Ring n'ouvre aucun port
  sur le réseau local.
- **Connexion** (Système, carte Ring, `web/src/maison/ui/RingAccount.svelte`) : Ring n'offre
  aucune page de connexion pour une autre application, et **le mot de passe ne passe jamais par
  Moli**. La personne fait un jeton sur son ordinateur avec le client de Ring (`npx -p
  ring-client-api ring-auth-cli` : e-mail, mot de passe et code 2FA y sont demandés par Ring,
  rien n'arrive à Moli), puis le colle dans la carte : l'appareil `ring:account` a un point
  d'écriture `Semantic::Secret`, `sign_in`, qui reçoit le jeton tel quel (brut, ou la forme
  base64 `{"rt", "hid"}` de ring-auth-cli : `hid` devient alors le `hardware_id` de Moli, le
  même « appareil client autorisé » que l'ordinateur). Moli le vérifie par un `POST
  oauth.ring.com/oauth/token` (`grant_type = refresh_token`, client `ring_official_android`,
  en-tête `hardware_id`) ; Ring le remplace aussitôt. Ce qui est collé n'est ni journalisé
  (`null` au journal), ni gardé comme état, ni affiché (`src/signin.rs`). `status` :
  `sign_in`, `connecting`, `connected`, `error`, `slow_down` ; `push` : `active`, `fallback`
  (le sondage seul), `off` (option), montré dans la carte Ring de Système.
- **Secrets** (écrits par le pilote) : `refresh_token`, **réécrit à chaque renouvellement** (Ring
  le remplace ; un jeton qui n'a pas pu être rangé n'est pas utilisé ; sans coffre, rien n'est
  envoyé à Ring : un jeton collé est consommé par sa première vérification), et `hardware_id`
  (celui du jeton collé, sinon un UUID tiré une fois, gardé pour toujours : Moli reste un seul
  « appareil client autorisé » du compte). Jeton refusé (400/401 sur le renouvellement) :
  oublié, retour à la connexion. `push_credentials` : l'appareil Firebase de Moli (Android id,
  jeton de sécurité, jeton FCM) et ses clés de déchiffrement (P-256, secret d'authentification),
  en un texte JSON, tirés et rangés par le pilote **avant** d'être donnés à Ring ; jamais au
  journal (`Debug` masqué).
- **Protocole** : `api.ring.com/clients_api`, `Authorization: Bearer` (une heure, renouvelé 5 min
  avant ou sur un 401, une fois). `POST /session` à la connexion ; `ring_devices` toutes les
  5 min (appareils, en ligne par `alerts.connection`, batterie `battery_life`, volume du
  carillon) ; `doorbots|chimes/<id>/health` toutes les 15 min (`latest_signal_strength`,
  `battery_percentage`) ; derniers événements toutes les `poll` s (10 par défaut, 5 au moins) :
  `locations/<loc>/devices/<id>/events?limit=5`, ou l'ancien `doorbots/<id>/history` si le
  premier répond 404. 429 : pause de 10 min.
- **Notifications push** (`src/push.rs`, `fcm.rs`, `mcs.rs`, `ece.rs`) : Moli reçoit les
  notifications de Ring comme l'appli Android. Enregistrement (une fois, gardé au coffre) :
  check-in GCM (`android.clients.google.com/checkin`, protobuf → Android id et jeton de
  sécurité), `c2dm/register3` (jeton GCM), installation Firebase
  (`firebaseinstallations.googleapis.com`, projet de l'appli Ring `ring-17770`) puis
  enregistrement FCM (`fcmregistrations.googleapis.com` : jeton GCM, clé publique P-256, secret
  d'authentification → jeton FCM). Ring reçoit ce jeton par `PATCH clients_api/device`
  puis Moli s'abonne à chaque caméra (`POST doorbots/<id>/subscribe` et `motions_subscribe` : sans
  eux, Ring se dit d'accord et n'envoie rien)
  (`push_notification_token`, `pn_service = fcm`, `pn_dict_version = 2.0.0`, même `hardware_id`
  que le reste : **pas de second appareil** dans le Centre de contrôle), à la connexion et toutes
  les 12 h avec un `POST /session` (hors des États-Unis, Ring oublie le jeton d'un client au bout
  d'un jour environ). Connexion MCS (`mtalk.google.com:5228`, TLS rustls, racines publiques,
  keepalive TCP) : login avec l'appareil GCM, battements de cœur (5 min ; un silence de deux
  périodes coupe), identifiants persistants des messages reçus redonnés au login suivant.
  Chaque message est déchiffré (RFC 8291 `aes128gcm`, ou l'ancien `aesgcm` de Firebase avec
  `crypto-key`/`encryption`) : `{"data": {"android_config", "data", …}}`, catégorie
  `com.ring.pn.live-event.ding` (appui) ou `.motion` (mouvement), `data.device.id`,
  `data.event.ding.id` et `created_at` (`model::pushed`). Même règle que le sondage, même
  dédoublonnage (identifiant de l'événement, `Watch::heard`) : jamais un événement de plus de
  90 s, jamais un d'avant le démarrage, jamais deux fois (poussé puis lu, ou l'inverse). Push
  tombé : `push = fallback`, le sondage reprend son rythme (`poll`) aussitôt, reconnexion avec
  recul exponentiel (2 s à 5 min) ; push actif : sondage toutes les 30 s au moins (filet), sauf
  pendant 15 min après un événement que le sondage a trouvé et que le push n'a pas apporté
  (alertes de mouvement coupées dans l'appli pour cet appareil, push devenu muet) : le sondage
  garde alors son propre rythme (`poll`), un mouvement est vu en `poll` s et non en 30. Trois
  événements lus par le sondage alors que le push se disait actif : nouvel enregistrement (une
  fois par jour au plus). Appareil refusé au login MCS : nouvel enregistrement. ECDH avec une
  clé qui dure : `p256` (pur Rust ; `ring` n'a que des clés à usage unique), HKDF et AES-GCM par
  `ring`.
- **Images** (`src/images.rs`, `SnapshotSource` déclaré au hub pour chaque sonnette et caméra,
  jamais pour un carillon) : `GET app-snaps.ring.com/snapshots/next/<id>
  ?after-ms=…&extras=force` (comme ring-client-api : la caméra prend une image et la réponse
  l'apporte, son heure dans `x-time-millis` ; 14 s au plus, sans retenir le client). Le `PUT
  snapshots/update` d'avant ne réveillait plus la sonnette : toujours la même image. Si elle ne
  donne rien, `POST snapshots/timestamps` (`{doorbot_ids}` → `timestamps[].timestamp`), puis `GET
  snapshots/image/<id>` (JPEG ; 404/410 : rien de disponible, l'image gardée est rendue). Jamais
  en boucle : à la demande d'une surface seulement, une par caméra à la fois (verrou du hub et
  cache du pilote), pas plus d'une demande par 60 s sur batterie (15 s sur secteur) ; entre deux,
  l'image gardée. Même horodatage que l'image gardée : pas de nouvelle lecture. Le client Ring est
  partagé entre la boucle et les images (`Arc<Mutex<Client>>`), le jeton renouvelé y est rangé
  par `SecretKeeper` (hors de la boucle du pilote). L'heure de l'image est montrée au point
  `image_at` (RFC 3339), que la tuile caméra affiche à la place de l'heure de lecture.
- **Modes** (`model::mode`, `lib.rs::command_received`) : un appareil `ring:location-<lieu>` par
  lieu qui répond, `GET/POST /api/v1/mode/location/<lieu>` sur l'hôte de l'appli
  (`prd-api-us.prd.rings.solutions`, comme ring-client-api et python-ring-doorbell aujourd'hui ;
  `app.ring.com` autrefois), mêmes en-têtes (`Bearer`, `hardware_id`, `user-agent`). Corps
  `{"mode": …}` ; réponse `{mode, lastUpdateTimeMS, readOnly, …}`. Point `mode` (enum
  `disarmed|home|away`, **`Semantic::Control`** : la garde retient tout ordre qui n'est pas `ui`
  avec session, `automation` ou `system` ; `household`, `assistant`, `mcp`, `api`, `cli` reçoivent
  une demande d'approbation, 202), `mode_since` (RFC 3339). Relu toutes les 30 s et juste après
  chaque ordre ; l'ordre est en erreur si Ring ne montre pas le mode demandé. `readOnly` (alarme
  Ring) : lu, refus d'écrire. `disabled`/`unset` : l'appareil est indisponible, sans mode.
- **Configuration** : `kind = "ring"`, options `poll` (10 s par défaut, 5 au moins ; 30 au moins
  quand le push marche), `push` (vrai par défaut ; faux pour un réseau qui bloque le port 5228) et
  `siren_seconds` (30 s par défaut, 1 à 120).
- **Commandes d'une caméra** (`lib.rs::switch_received`, repris du pilote écrit à part le 20 oct.
  d'après HA et python-ring-doorbell) : `light` (`PUT …/doorbots/<id>/floodlight_light_on|off`),
  `siren` (`PUT …/siren_on?duration=<siren_seconds>`, `…/siren_off` ; **`Semantic::Control`**,
  un agent demande), `motion_detection` (`PATCH /devices/v1/devices/<id>/settings`,
  `{"motion_settings": {"motion_detection_enabled": …}}`, `Semantic::Config`). Corps `null` sur
  chaque PUT (Ring l'exige depuis octobre 2024). Capacités : listes de modèles de
  python-ring-doorbell (projecteur, sirène), `settings.motion_detection_enabled` présent ;
  batterie : deux baies additionnées, plafonnée à 100. Valeur montrée dès que Ring accepte, puis
  confirmée par la lecture suivante de `ring_devices` (`led_status`, `siren_status`).
- **Points** : sonnette `doorbell` (impulsion, vrai 10 s), `motion` (vrai 60 s après le dernier),
  `battery` (%), `wifi_signal` (dBm), `image_at` ; caméra : les mêmes sans `doorbell` ; carillon :
  `volume` (0 à 11), `wifi_signal` ; Surveillance Ring : `mode` (écrivable), `mode_since`. En
  ligne : disponibilité de l'appareil.
- **Pièges** : un événement est dit **une fois** (poussé ou lu), s'il a moins de 90 s, **jamais**
  s'il date d'avant le démarrage ou la reconnexion, ni depuis la première lecture après eux (elle
  ne fait qu'apprendre ce qui est là) : jamais de « on sonne » périmé. Le journal dit pour chaque
  événement `by = push|poll` et `delay_ms` (entre l'heure de Ring et son arrivée dans Moli).
  La clé d'API Firebase de l'appli Ring (publique, dans chaque copie de l'appli) est écrite en
  deux morceaux dans `fcm.rs` pour que `scripts/leak-check.sh` continue de chercher les vraies. `doorbell` et `motion` repartent à faux à chaque démarrage, et dès que Ring devient
  injoignable (les appareils passent alors indisponibles jusqu'à la reconnexion).
- **Tests** : réponses capturées anonymisées (`integrations/ring/fixtures/`) rejouées par un faux
  transport (`src/net.rs`) : jeton collé (brut ou forme ring-auth-cli) vérifié et son
  `hardware_id` adopté, texte qui n'est pas un jeton jamais envoyé à Ring, jeton refusé, jamais
  de mot de passe dans une requête, rotation du jeton rangée avant usage, expiration (temps
  simulé), 401 puis renouvellement, jeton révoqué, 429 ; lecture des appareils, santé,
  événements des deux adresses ; fraîcheur des événements. Push : vecteurs de la RFC 8291
  (`ece.rs`), `aesgcm` chiffré puis déchiffré, enregistrement complet sur un faux transport
  (`fcm.rs`), login, battements de cœur, trame coupée, appareil refusé et trame géante sur un
  tube (`mcs.rs`), notifications anonymisées (`push-ding.json`, `push-motion.json`, reconstituées
  d'après les types de ring-client-api), dédoublonnage push/sondage (`model.rs`), et le pilote
  complet (`lib.rs`) : identifiants gardés réutilisés, nouvel enregistrement rangé au coffre avant
  d'être donné à Ring, appui poussé dit tout de suite et une fois, appui ancien jamais dit, repli
  quand le serveur push tombe.
- **Non vérifié** (jamais tourné contre les serveurs Ring) : `POST /session` (non bloquant si
  refusé), la forme exacte de `locations/<loc>/devices/<id>/events` (d'où le repli sur
  `history`), `chimes/<id>/health` ; les instantanés (`snapshots/update`, `timestamps`, `image`)
  et les modes (hôte de l'appli, forme de la réponse), écrits d'après ring-client-api et
  python-ring-doorbell, rejoués sur des fixtures anonymisées (`snapshots-timestamps.json`,
  `mode-location.json`) par les tests de `lib.rs` (pilote complet sur un faux transport : cache
  d'image, horodatage jamais rajeuni, refus par origine, relecture après ordre, changement vu
  depuis l'appli). Les notifications push (enregistrement Firebase, `PATCH clients_api/device`,
  forme des messages) : écrites d'après ring-client-api 14.3 et @eneris/push-receiver 4.4, jamais
  reçues d'un vrai compte. Marche à suivre au premier essai : `integrations/ring/onboarding.md`.
- **Décisions** : seul le mode s'écrit, par une personne (`Semantic::Control`) ; images à la
  demande seulement, jamais en boucle (batterie, quotas) ; notifications push de Ring (FCM) avec
  le sondage comme filet (le sondage seul mettait 5 à 20 s : un automatisme « mouvement → lumière »
  arrivait trop tard) ; client FCM écrit dans le crate (aucune dépendance lourde : `p256` pour la
  courbe, le reste déjà là) ; « en ligne » par la disponibilité de l'appareil, pas par un point
  `online` ; `hardware_id` tiré une fois et gardé au coffre.
- **Suites** : volume du carillon en écriture, vidéo en direct, sirène et lumière.

## `sonos` : enceintes Sonos (`crates/moli-sonos`)

- **Couvre** : un lecteur Sonos par instance.
- **Protocole** : UPnP/SOAP en HTTP local, port **1400** (`AVTransport`, `RenderingControl`). Description lue sur `/xml/device_description.xml`. Interrogation toutes les 2 s (4 appels SOAP).
- **Configuration** : `host` seul (pas de découverte SSDP).

```toml
[[driver]]
id = "sonos"
kind = "sonos"
[driver.options]
host = "192.168.1.x"
```

- **Secrets** : aucun.
- **Points** : `playing` (lecture/pause), `volume` (0-100 %), `mute` **écrivables** ; `state`, `title`, `artist` en lecture (métadonnées DIDL échappées).
- **Identité** : UDN UPnP. Nom et pièce natifs = `roomName` Sonos.
- **Annonces vocales** (`[driver.options.announce]` : `media_base`, `tts`, `voice`, `volume`) :
  un point `announce` (texte, écriture seule). Une annonce est une commande comme une autre
  (garde et journal ; un agent ne parle pas la nuit sans accord). Le texte (500 caractères au
  plus) est dit par **Piper en local** (protocole Wyoming, `moli-net::wyoming`), le son est
  publié 5 minutes sous un nom imprévisible (`GET /api/media/<128 bits>.wav`), puis joué en
  **clip audio** par l'API locale du Sonos (WebSocket TLS sur 1443, `moli-net::ws`) : la
  musique baisse, l'annonce passe, la musique revient d'elle-même, comme le script HA
  `announce_sonos`. Le certificat du Sonos est épinglé au premier contact (secret
  `sonos/ws_cert`). Une annonce à la fois, dans l'ordre ; la commande répond tout de suite,
  un échec est journalisé dans les logs.
- **Pièges** : description injoignable au démarrage = échec du pilote, relancé par le superviseur. Pas de gestion des groupes Sonos.
- **Tests** : lecture du SOAP et du DIDL doublement échappé.

## `alexa` : enceintes Amazon Echo (`crates/moli-alexa`)

- **Couvre** : les Echo (Dot, Show, Spot) et les groupes multi-pièces d'un compte Amazon.
- **Protocole** : HTTPS vers l'interface de l'appli Alexa (`alexa.amazon.fr`…), non officielle,
  comme Alexa Media Player (Home Assistant), alexapy et alexa-remote2. Connexion par la
  page Amazon elle-même (adresse collée dans le tableau de bord), jeton de rafraîchissement au
  coffre, cookies renouvelés tous les 4 jours.
- **Configuration** : `domain` (le site du compte), `music` (service par défaut, vide = celui
  du compte). Guide d'installation : `integrations/alexa/README.md`.
- **Points** : `playing`, `volume`, `play` (une recherche), `say`, `announce`, `command`
  **écrivables** ; `state`, `title`, `artist` en lecture. `playing` est **nul** (et `state`
  `unknown`) quand aucune réponse d'Amazon ne décrit l'enceinte : jamais « à l'arrêt » affirmé
  sur un silence, le tableau de bord enverrait « lecture » par-dessus la musique.
- **Ce qui joue** (`media.rs`) : les sessions média du compte (`np/list-media-sessions`, par la
  première forme de requête acceptée : avec `deviceSerialNumber` et `deviceType`, puis sans,
  puis sans avec `Routines-Version`), le lecteur de chaque enceinte restante (`np/player`), son
  ancien état média (`media/state`) quand le lecteur répond 400 ou un état vide, puis les
  groupes qui jouent pour leurs membres.
- **Ordres** (`queue.rs`) : une file par compte, un ordre à la fois, au moins 1 s d'écart ;
  plusieurs valeurs en attente pour un même point ne gardent que la dernière ; un `429 Rate
  exceeded` est réessayé une fois après 2 s. Un volume accepté est posé tout de suite et
  les volumes relus 5 s plus tard (sinon toutes les 2 min).
- **Pièges** : `list-media-sessions` sans paramètre répond 400 sur un compte récent ;
  `np/player` répond 400 ou `state: null` pour un Echo Dot même en lecture ; Amazon limite
  les ordres rapprochés. Le journal debug (`moli_alexa=debug`) décrit la forme des réponses
  (clés, statuts, nombre de sessions, message des refus), jamais un nom, une série ni un titre.
- **Tests** : fixtures anonymisées (`crates/moli-alexa/fixtures/`), inconnu contre inactif,
  file des ordres, message des refus.

## `philips` : télé Philips Android (`crates/moli-philips`)

- **Couvre** : alimentation, volume, sourdine, Ambilight, application en cours, touches de télécommande ; côté Android : **ouvrir une appli** et **ce qui se joue** (titre, image, lecture/pause).
- **Protocole** : API JointSpace en HTTPS local, port **1926**, authentification **digest** MD5 avec les identifiants d'appairage, certificat épinglé. Interrogation toutes les 5 s. Wake-on-LAN (UDP broadcast, port 9) pour allumer.
- **Configuration** :

```toml
[[driver]]
id = "tele"
kind = "philips"
[driver.options]
host = "192.168.1.x"
mac = "aa:bb:cc:dd:ee:ff"   # pour le Wake-on-LAN
# api_version = 6           # défaut
```

- **Côté Android** (`crates/moli-androidtv`, réutilisable pour toute Google TV) : Android TV Remote v2 (TLS **6466**, certificat client, messages protobuf préfixés d'un varint ; la télé parle d'abord, ping toutes les 5 s, connexion morte après 16 s de silence) et Google Cast (TLS **8009**, enveloppe protobuf autour de JSON : état du récepteur puis canal média de l'appli). Deux connexions tenues par le pilote, reprises de 5 s à 60 s (veille profonde = ports fermés). Un ordre donné pendant une coupure est refusé, jamais rejoué.
- **Secrets** : `username`, `password` (identifiants d'appairage JointSpace, posés par l'humain), `cert` écrit par le pilote ; `atv_cert` / `atv_key` (PEM, l'appairage Android TV Remote **repris de HA**, `.storage/androidtv_remote_*.pem`, par tube) ; `atv_pin`, `cast_pin` écrits par le pilote. Le JointSpace ne s'appaire pas depuis Moli (provenance des identifiants : à vérifier, probablement repris de HA) ; l'**Android TV Remote**, si : points `pairing` / `pairing_code`, comme le pilote `androidtv` ci-dessous (la télé n'affiche un code que si on le demande : `pairing` = `code`).
- **Points** : `power`, `volume` (0 à max lu sur la télé, 60 par défaut), `mute`, `ambilight` **écrivables** ; `app` : l'appli au premier plan (paquet Android, dit par Android TV Remote : JointSpace ne la connaît pas sur une Google TV), **écrire** un paquet, un lien ou le nom d'une appli connue (Netflix, YouTube, Disney+, Prime Video, Jellyfin, Moonlight) l'ouvre : son lien web d'abord (une Google TV peut refuser `market://launch?id=…`, vu sur une Philips le 9 oct.), puis celui du Store (`moli_androidtv::remote::app_links`). L'ordre attend la réponse de la télé : l'appli à l'écran ou 1 s sans refus = ouverte ; tous les liens refusés = erreur « la télé a refusé d'ouvrir … », dite à qui a demandé ; `media_app`, `media_state` (`playing`, `paused`, `buffering`, `idle`), `media_title`, `media_subtitle`, `media_image` (URL), `media_duration`, `media_position` (s) en lecture (Cast) ; `media_control` (`play`, `pause`, `stop`) en écriture seule ; `key` en **écriture seule** (enum de 24 touches : curseurs, `Confirm`, `Back`, `Home`, lecture, volume, chaînes, `Source`, `WatchTV`…).
- **Pièges** : la télé route sur l'en-tête `Host` **complet** : sans le port, elle répond 404 (d'où le `Host` avec port de `PinnedHttps`). Allumage : WoL puis 5 essais espacés de 2 s (l'API se réveille après). Extinction : `powerstate = Standby`, sinon touche `Standby` **seulement si** la télé est allumée (la touche bascule). Un appui de touche n'est jamais rejoué. En veille profonde l'API dort : appareil hors ligne et `power = false`.
- **Identité** : ⚠️ l'id natif est **l'adresse `host`** (`ctx.device_id(&config.host)`), pas un identifiant de l'appareil : un changement d'IP créerait un nouvel appareil.
- **Tests** : digest vérifié sur l'exemple de la RFC 2617.

## `androidtv` : télé Android TV / Google TV (`crates/moli-androidtv`)

- **Couvre** : toute télé ou boîtier Android TV / Google TV, sans API du fabricant : touches, marche/veille, volume, sourdine, appli au premier plan et ouverture d'une appli, texte dans le champ ouvert, ce qui se joue (Cast). Même logique Android que Philips (module partagé `link.rs`).
- **Protocole** : Android TV Remote v2 (TLS **6466**, certificat client) et Google Cast (TLS **8009**), comme ci-dessus ; **appairage intégré** « polo » (TLS **6467**, `pairing.rs`) : Moli crée un certificat RSA 2048 (crates `rsa` et `rcgen`, MIT/Apache-2.0 ; `rsa` ne sert qu'à générer la clé, ring signe), la télé affiche 6 caractères hexadécimaux, le secret envoyé est le SHA-256 des modules et exposants des deux certificats et des deux derniers octets du code (le premier octet du code doit être le premier du hash : un code mal tapé est refusé avant tout envoi). Messages `OuterMessage` (`protocol_version` 2, `status` 200) préfixés d'un varint, d'après `polo.proto` d'androidtvremote2 (Apache-2.0, aucun code repris).
- **Configuration** :

```toml
[[driver]]
id = "tele-chambre"
kind = "androidtv"
[driver.options]
host = "192.168.1.x"
mac = "aa:bb:cc:dd:ee:ff"   # facultatif : Wake-on-LAN depuis la veille profonde
name = "Télé de la chambre" # facultatif
```

- **Appairage** (`pairer.rs`, partagé avec `philips`) : non appairé, le pilote attend (`wait_for`, la marche à suivre) et demande **une fois** un code par lui-même (toutes les 30 s tant que la télé ne répond pas, jamais plus après qu'elle en a montré un) ; ensuite seulement sur demande (`pairing` = `code`). Le code se tape dans le tableau de bord (`pairing_code`, sémantique `Secret` : jamais d'un agent, jamais journalisé ni gardé). Réussi : `atv_cert` / `atv_key` au coffre, la télécommande démarre.
- **Points** : `power`, `volume` (0 à max dit par la télé ; réglé par appuis successifs, au plus 40 par ordre : le protocole n'a pas de volume absolu), `mute`, `app`, `text`, `key` (34 touches, mêmes noms que les autres télés, codes `KeyEvent` d'Android), `media_*`, `media_control`, `pairing` (`paired`, `code`, `needed`, `waiting`), `pairing_code`.
- **Pièges** : POWER est une bascule : appuyée seulement si l'état connu (message `RemoteStart`) diffère. Télécommande injoignable = veille profonde : hors ligne, `power = false`, l'allumage passe par le Wake-on-LAN.
- **Identité** : l'adresse `host`, comme Philips.
- **Tests** : l'échange d'appairage rejoué octet par octet (`integrations/androidtv/fixtures/pairing.txt`, encodé indépendamment d'après `polo.proto`), un appairage complet contre une fausse télé en TLS (certificats RSA générés), le calcul du secret, les touches, le volume par appuis.
- **À vérifier sur la vraie télé** : voir `integrations/androidtv/README.md`.

## `hisense` : télé Hisense VIDAA (`crates/moli-hisense`)

- **Couvre** : une télé Hisense sous VIDAA (pas Android TV : celles-là prennent `androidtv`), par le protocole de la télécommande de l'appli VIDAA, **MQTT sur TLS servi par la télé** (port **36669**) : marche/veille, volume absolu, sourdine, entrée, appli au premier plan et ouverture d'une appli, touches, ce qui est à l'écran. Rien dans le cloud.
- **Protocole** (`protocol.rs`) : sujets `/remoteapp/tv/<service>/<client_id>/actions/<action>` en envoi, `/remoteapp/mobile/<client_id>/#` et `/remoteapp/mobile/broadcast/#` en réception (les sujets exacts aussi : certains firmwares refusent les jokers ; une double livraison est sans effet, chaque lecture est idempotente). Charges JSON, nombres parfois en chaînes, lus avec tolérance. Certificat de la télé épinglé au premier contact (`PinnedTls`, secret `pin`) ; certificat client de l'appli VIDAA présenté s'il est fourni (`PinnedTls::with_client_cert`, secrets `client_cert` / `client_key`, PEM) : exigé par les télés récentes, **jamais embarqué** (il est à Hisense ; `integrations/hisense/onboarding.md` dit où le prendre).
- **Identifiants** (`credentials.rs`) : anciens firmwares `hisenseservice` / `multimqttservice` (`static`, le client id autorisé après le code) ; récents : `client_id`, `username`, `password` calculés d'une MAC cliente (Moli s'en invente une, locale, secret `client_mac`), de l'heure en secondes et de constantes (MD5 ; algorithme de l'appli relu par pyvidaa, vecteur vérifié rejoué en test sur une MAC fictive). Schéma selon `transport_protocol` lu dans `http://<télé>:38400/MediaServer/rendererdevicedesc.xml` (repli 18400) : ≥ 3290 `modern`, 3000 à 3285 `middle`, sinon `static` (puis `legacy`) ; un refus (CONNACK 4 ou 5) fait essayer le suivant ; option `auth` pour forcer.
- **Configuration** :

```toml
[[driver]]
id = "tele-salon"
kind = "hisense"
[driver.options]
host = "192.168.1.x"
mac = "aa:bb:cc:dd:ee:ff"   # facultatif : Wake-on-LAN depuis la veille profonde
name = "Télé du salon"      # facultatif
auth = "auto"               # facultatif : static, legacy, middle, modern
```

- **Appairage** : non appairé, le pilote attend (`wait_for`, la marche à suivre) et demande un code par lui-même (`vidaa_app_connect`, ou `gettvstate` sur l'ancien firmware, toutes les 30 s tant que la télé n'a rien montré) ; ensuite sur demande (`pairing` = `code`). La télé affiche **4 chiffres**, tapés dans le tableau de bord (`pairing_code`, sémantique `Secret`, numérique 0 à 9999 : la carte en déduit la longueur), envoyés `{"authNum": N}` ; `{"result":1}` ou `{"result":100,"info":"Wrong authNum!!"}`. Puis `gettoken` donne `accesstoken`, `refreshtoken` et leurs durées en jours (lues ; 2 et 30 par défaut si absentes). Le secret `session` (JSON) garde le schéma, le `client_id` et le `username` que la télé a liés aux jetons : les connexions suivantes les **gardent tels quels**, jeton d'accès en mot de passe, puis jeton de rafraîchissement et `gettoken` à l'approche du terme. Une session refusée (la télé l'a oubliée, veille profonde sur certains firmwares) est effacée et l'appairage redemandé. Anciens firmwares : pas de jetons, le code seul autorise le client id (la session garde le mot de passe pris).
- **Points** : `power`, `volume` (0 à 100, `changevolume` ; broadcast `volumechange`, `volume_type` 0 = niveau, 2 = sourdine), `mute`, `source` (énumération de `sourcelist`, les noms affichés ; `changesource`), `app` (`applist` ; les paquets Android du Salon sont reconnus : `com.netflix.ninja` → Netflix ; `launchapp`), `screen` (`sourceswitch` : l'entrée, `livetv` : chaîne et programme, `app` : l'appli, sinon le `statetype`), `key` (38 touches, mêmes noms que les autres télés ; `Back` → `KEY_RETURNS`, `KEY_BACK` rembobine), `pairing` (`paired`, `code`, `needed`, `waiting`), `pairing_code`.
- **Pièges** : `KEY_POWER` est une bascule : appuyée seulement si l'état connu diffère. `statetype` `fake_sleep_0` ou `poweroff` = éteinte, le courtier répond encore (`fake_sleep_1` = elle se rallume). Veille profonde = courtier injoignable = hors ligne, `power = false` ; `power = true` envoie un Wake-on-LAN sur `mac`, puis `KEY_POWER` si la télé revient en veille. `gettvstate` toutes les 30 s (certains firmwares ne disent que les changements).
- **Identité** : l'adresse `host`, comme Philips et Android TV.
- **Tests** : les messages documentés par ces projets rejoués depuis `integrations/hisense/fixtures/` (état `sourceswitch`, `livetv`, `app`, veille ; `sourcelist`, `applist`, `getvolume`, sourdine ; réponses au code ; `tokenissuance`), le vecteur d'identifiants des trois schémas, la description UPnP, la session (quel mot de passe, quand renouveler), les touches, la résolution des applis.
- **Sources** (MIT, aucun code repris) : newAM/hisensetv, sehaas/ha_hisense_tv, stevene1919/hisense_vidaa, warrenrees/pyvidaa. **À vérifier sur la vraie télé** : `integrations/hisense/README.md`.

## `orange` : décodeur TV Orange (`crates/moli-orange`)

- **Couvre** : la télécommande locale du décodeur (Sagem WHD95…) : marche/veille, ce qui est à l'écran, touches. HTTP en clair, port 8080, sans appairage (`/remoteControl/cmd?operation=10` : l'état ; `operation=01&key=<code>&mode=0` : une touche, codes d'entrée Linux). Marche = touche bascule, appuyée seulement si elle change quelque chose. Points `power`, `screen`, `key` (mêmes noms que les autres télés). Détails : `integrations/orange/README.md`.

## `frigate` : NVR Frigate (`crates/moli-frigate`)

- **Couvre** : caméras de Frigate : mouvement, objets vus, interrupteurs de Frigate, images. Et le **serveur** (appareil « Serveur Frigate », `<instance>:frigate-server`, déclaré au premier `frigate/stats`) : `running`, `version`, `uptime` (h), `inference_speed` (ms, premier détecteur), `detection_fps`, `gpu_load` et `cpu_load` (%).
- **Protocole** : sujets MQTT publiés par Frigate (`frigate/<caméra>/…`), sur le même broker que Z2M. Images par l'API HTTP interne de Frigate (`/api/<caméra>/latest.jpg?h=720`, port interne non authentifié).
- **Configuration** (tout a une valeur par défaut) :

```toml
[[driver]]
id = "frigate"
kind = "frigate"
# [driver.options]
# host = "127.0.0.1"
# port = 1883
# base_topic = "frigate"
# api = "http://127.0.0.1:5000"
```

- **Secrets** : aucun. ⚠️ Pas d'option d'identifiants MQTT (contrairement à `z2m`).
- **Points** : `motion`, `status` (texte), compteurs `person`, `car`, `dog`, `cat`, `bird`, `all` ; `detection`, `recording`, `snapshots` **écrivables** (publiés sur `…/<switch>/set` en `ON`/`OFF`).
- **Découverte** : une caméra apparaît quand elle publie `motion` ou l'état de `detect` (les zones publient aussi des comptes : elles sont ignorées). Disponibilité globale via `frigate/available`.
- **Identité** : nom de la caméra dans la config Frigate (c'est l'identifiant de Frigate).
- **Pièges** : abonnements ciblés, jamais les JPEG retenus (`…/snapshot`) ni `stats`. Broker injoignable : commandes refusées (pas mises en file), nouvel essai après 5 s.
- **Tests** : correspondance sujets → points.

## `bambu` : imprimante Bambu Lab (`crates/moli-bambu`)

- **Couvre** : A1, P1, X1. Écritures : la lumière et `control` (`pause`, `resume`, `stop`, envoyés comme ha-bambulab : `{"print": {"command": …}}`), de sémantique `control` : **un agent qui les demande attend un humain** (garde du hub). Pas encore vu en vrai.
- **Protocole** : MQTT local en **TLS 8883**, utilisateur `bblp`, mot de passe = code d'accès. Sujets `device/<série>/report` et `device/<série>/request`.
- **Filament** (`src/ams.rs`) : chaque unité AMS devient un appareil `<série>_AMS_<n>` (emplacements 1 à 4 en clair, « PLA Basic · #FF6A13 · 85 % » ou « vide », indice d'humidité, température, en cours d'utilisation) et la bobine externe `<série>_ExternalSpool` (bobine, en cours d'utilisation), déclarés au premier rapport qui les cite. Les rapports partiels sont fusionnés clé par clé (un delta de l'AMS n'efface pas le reste). Format d'après le rapport MQTT documenté que lit ha-bambulab ; **pas encore vu en vrai**.
- **Configuration** :

```toml
[[driver]]
id = "bambu"
kind = "bambu"
[driver.options]
host = "192.168.1.x"
serial = "<numéro de série>"   # affiché sur l'imprimante et dans Bambu Studio
name = "Bambu A1"              # optionnel
```

- **Secrets** : `access_code` (code affiché sur l'imprimante, posé par l'humain), `cert` écrit par le pilote.
- **Points** : `state`, `progress` (%), `remaining` (min), `nozzle_temperature`, `nozzle_target`, `bed_temperature`, `bed_target`, `job`, `layer`, `total_layers`, `error`, `wifi_signal` (dBm), `printing` ; `light` (lumière de chambre) **écrivable**.
- **Identité** : numéro de série.
- **Pièges** : certificat épinglé au premier contact, **avant** l'envoi du code ; imprimante souvent éteinte (prise connectée) : nouvel essai d'épinglage chaque minute, puis pause de 30 s entre reconnexions. Les rapports sont des **deltas** fusionnés dans le dernier état ; rapport complet (`pushall`) demandé toutes les 5 min. Ne jamais journaliser les `MqttOptions` (le `Debug` affiche le mot de passe).
- **Tests** : rapport fusionné → points.

## `moonraker` : imprimantes 3D Klipper (`crates/moli-moonraker`)

- **Couvre** : toute imprimante Klipper avec l'API Moonraker (vue sur un Snapmaker U1 ; Voron, Prusa sous Klipper…). Paquet `integrations/klipper` ; le profil `moonraker` (lecture seule) reste pour qui n'a besoin que de l'état.
- **Protocole** : HTTP local, sans authentification (port 7125). Au premier contact : `printer/info` (nom d'hôte = identité), `printer/objects/list` (la **forme** : têtes `extruder…`, plateau, capteur d'enceinte `temperature_sensor cavity|chamber`, lumière `led …`/`neopixel …`, table de filaments Snapmaker `print_task_config`), `machine/system_info` (modèle, s'il le dit). Puis une seule requête `objects/query` toutes les **5 s en impression, 15 s sinon, 30 s éteinte** ; métadonnées du fichier à chaque nouveau travail (estimation du trancheur, vignette) ; totaux de l'historique toutes les 10 min.
- **Configuration** : `host`, `port` (7125), `name` (par défaut le modèle annoncé, sinon le nom d'hôte).
- **Points** : `state` (`standby`, `printing`, `paused`, `complete`, `cancelled`, `error` ; Klipper arrêté = `error` avec sa raison dans `message`), `printing`, `progress` (%), `remaining` (min : moyenne de l'estimation du trancheur et de l'avancée du fichier), `job`, `layer`, `total_layers`, `print_duration` (min), `filament_used` (m), `nozzle_temperature`/`nozzle_target` (tête active), `active_tool`, `tool<N>_temperature`/`_target`/`_filament` (« PLA Basic · Snapmaker », « vide »)/`_color` (`#rrggbb`), `bed_*`, `chamber_temperature`, `message`, `jobs_total`, `print_hours_total`, `filament_total` (m). **Écrivables** : `light` (`SET_LED … RED/GREEN/BLUE/WHITE`), `control` (`pause`, `resume`, `cancel` → `POST /printer/print/<ordre>`), de sémantique `control` : un agent attend un humain.
- **Image** : la vignette du travail (la plus grande que le trancheur a mise dans le G-code) sert d'image de l'appareil (`/api/devices/{id}/snapshot`).
- **Pas fait** : lancer une impression (le plateau doit être libre : un humain sur place), la caméra (le flux du U1 ne répond pas en HTTP local), le flux en direct par websocket (le relevé toutes les 5 s suffit).
- **Tests** : réponses réelles du U1 (`integrations/klipper/fixtures/u1.json`) → forme, points, valeurs ; estimation du temps restant ; Klipper arrêté ; ordres → requêtes.

## `tapo` : ampoules et prises TP-Link Tapo (`crates/moli-tapo`)

- **Couvre** : marche/arrêt, luminosité, température de couleur, couleur.
- **Protocole** : 100 % local, HTTP (port 80) avec le chiffrement **KLAP v2** : `handshake1` / `handshake2`, cookie `TP_SESSIONID`, AES-128-CBC + signature SHA-256. Interrogation toutes les 5 s.
- **Configuration** : `host`, `port` (80 par défaut), `mac` (facultative : pour retrouver l'ampoule si la box lui donne une autre adresse avant que Moli ait appris sa MAC).
- **Secrets** : `auth_hash` = `sha256(sha1(utilisateur) + sha1(mot de passe))` en base64, comme HA le garde ; jamais le mot de passe. `moli-os secrets set <instance> auth_hash`.
- **Points** (selon ce que l'appareil annonce), **tous écrivables** : `on`, `brightness` (1-100 %), `color_temp` (2500-6500 K), `hue` (0-360), `saturation` (%).
- **Identité** : `device_id` renvoyé par l'appareil (à défaut : l'adresse `host`). Nom = `nickname` décodé.
- **Adresse qui change** : comme les profils (`profils.md`, « Une adresse qui change », même `moli_net::lan::relocate`, même `data/addresses.json`) : injoignable (3 relevés en marche, ou au démarrage), l'ampoule est cherchée par sa MAC (retenue, sinon celle de `mac`) ; une candidate n'est prise que si elle réussit la poignée de main KLAP avec la clé du compte (`handshake1` prouve que l'appareil la connaît avant que Moli envoie quoi que ce soit) **et** donne le même `device_id`. Journal « retrouvé à une nouvelle adresse ». Une autre ampoule à une adresse apprise n'est jamais prise ; à l'adresse de la config, jamais seule quand la MAC de la sienne est connue (coupée au mur des heures, c'est normal, et toutes les ampoules du compte réussissent la poignée de main) : pour remplacer une ampoule à la même adresse, donner sa MAC dans `mac`. Une adresse ou une MAC changée par une personne est obéie. Tant qu'elle est introuvable, chaque minute : l'adresse où elle a répondu la dernière fois, puis celle de la config. En marche, un autre `device_id` à l'adresse arrête le pilote (relancé, il cherche).
- **Pièges** : ampoule coupée au mur : statut `waiting` et nouvel essai chaque minute. Session expirée : une nouvelle poignée de main, une fois. Un changement de teinte/saturation remet `color_temp` à 0 (et inversement côté appareil).
- **Tests** : session KLAP identique **octet par octet** à python-kasa ; lecture de `get_device_info`.

## `igd` : box internet (`crates/moli-igd`)

- **Couvre** : toute passerelle UPnP IGD (Livebox, Freebox…) : connexion, IP publique, durée, débit de ligne. **Lecture seule.**
- **Protocole** : UPnP local : SSDP puis SOAP (`WANIPConnection`, `WANCommonInterfaceConfig`). Interrogation toutes les 10 s.
- **Configuration** :

```toml
[[driver]]
id = "box"
kind = "igd"
[driver.options]
location = "http://<box>:<port>/<chemin>/gatedesc.xml"   # optionnel : saute la découverte
```

- **Secrets** : aucun.
- **Points** : `connected`, `external_ip`, `uptime` (s), `line`, `line_down` et `line_up` (Mbit/s). **Aucun débit instantané** : les compteurs UPnP des box sont faux (une Livebox annonce des Go/s).
- **Identité** : numéro de série de la box (`serialNumber`), à défaut son UDN, à défaut l'adresse. Une Livebox tire un nouvel UDN à chaque redémarrage : l'UDN seul coupait la box en deux. Changé le 14 oct. 2026 (avant : l'UDN) : l'appareil de la box change d'identifiant une fois à la mise à jour (étiquette, pièce et historique de la box à reprendre).
- **Découverte** : dans l'ordre, la description où la box a été trouvée la dernière fois (`data/addresses.json`, tant que `location` n'a pas changé), l'URL configurée, tout ce qui répond à `upnp:rootdevice` (3 s). Si une box est déjà connue, seule celle qui a le même numéro de série est prise pendant environ une heure, puis une autre (box remplacée) ; l'URL configurée reste la parole d'une personne. Introuvable : le pilote **écoute les annonces SSDP** (`NOTIFY ssdp:alive`, port 1900 partagé avec les autres logiciels de la machine, socket lié au groupe SSDP et gardé ouvert tant qu'elle est introuvable : rien n'est manqué entre deux essais) et recommence chaque minute ; une box qui redémarre annonce sa nouvelle description. Seules les annonces d'un appareil du réseau privé, dont la description est sur lui-même, sont retenues. En marche, après 6 échecs (1 min) : nouvelle recherche, sinon le pilote repart en écoute.
- **Retrouvée ailleurs** : une ligne au journal (« retrouvé à une nouvelle adresse », ancienne → nouvelle description) ; `location` n'est jamais réécrite.
- **Pièges** : la Livebox ne répond aux recherches SSDP que pour un autre de ses services (`WFADevice`, port 1990), jamais pour sa passerelle (port 60000, chemin tiré au redémarrage) : elle n'est connue que par ses annonces, peu fréquentes hors redémarrage. Fixer `location` accélère le premier démarrage.
- **Tests** : conversion en Mbit/s, identité (numéro de série, UDN, adresse), annonces retenues ; parsing UPnP et annonces dans `crates/moli-net/src/upnp.rs`.
## `ipp` : imprimante réseau (`crates/moli-ipp`)

- **Couvre** : toute imprimante IPP Everywhere / AirPrint (Canon, Epson, HP, Brother depuis ~2013) : état en mots, niveau de chaque cartouche, file, dernière impression ; **imprimer depuis Moli** (photo, pages d'un PDF rendues par le tableau de bord), « Faire clignoter », « Annuler ».
- **Protocole** : IPP 2.0 en HTTP sur 631 (`/ipp/print`), codé dans le crate (RFC 8010, collections ignorées entières). État toutes les 30 s, 4 s pendant une impression.
- **Configuration** : `host` ; `port` (631) et `path` (`/ipp/print`) facultatifs.
- **Secrets** : aucun.
- **Points** : `state` (`idle`/`processing`/`stopped`), `status` (texte), `ink_N` (%, `null` = inconnu), `ink_low`, `jobs`, `job` ; boutons `identify`, `cancel` (Control : un agent passe par un humain).
- **Impression** : `POST /api/devices/<id>/print` (JPEG, 16 Mo par page), tableau de bord de la maison seulement, vérifié avant de lire le corps, 40 pages / 10 s. File en mémoire bornée à 32 Mo (Moli vit dans 128 Mo), envoyée page par page par une tâche à part ; « Annuler » vide la file (époque) et annule la page en cours ; la file attend quand le papier manque ou bourre.
- **Pièges** : une jet d'encre lit le document en imprimant (envoi jusqu'à 15 min) ; une Canon dont les cartouches sont rechargées annonce 0 % ; éteinte au bouton = hors ligne (normal), sauf « Auto power on ».
- **Tests** : réponse réelle d'une Canon MG3600 (`integrations/ipp/fixtures/`), file bornée, annulation, pause sans papier.

## `host` : la machine de Moli et les ordinateurs (`crates/moli-host`)

- **Couvre** : la machine où tourne Moli (l'hôte) par `/proc` et `/sys`, sans privilège : processeur, charge, mémoire, échange, températures (paquet CPU, NVMe), réseau, durée ; et les **ordinateurs de la maison** : allumés (port, ou adresse retrouvée par la MAC dans `/proc/net/arp`), réveillés par Wake-on-LAN (`moli_net::wol`), et avec l'**agent Moli** (`agent/windows/`) tout ce qu'ils font et des ordres en retour.
- **Configuration** :

```toml
[[driver]]
id = "machines"
kind = "host"
[driver.options]
name = "serveur"
[[driver.options.machines]]
id = "pc-bureau"
name = "PC de bureau"
host = "192.168.1.x"
mac = "aa:bb:cc:dd:ee:ff"
agent_sha256 = "<sha256 du jeton de l'agent : le jeton reste sur le PC>"
```

- **Agent** (`agent/windows/`) : `POST /api/machines/<id>/report` toutes les 5 s (jeton porteur) → `{ orders, every }` ; rien n'écoute sur le PC. Ordres : `shutdown` (30 s d'avis), `restart`, `sleep`, `remote` : l'appli Claude (Remote Control) et l'appli Codex (exec-server vers Codex Cloud) ouvertes pour le téléphone, aussi à chaque ouverture de session. Le détail (processus, disques) : `GET /api/machines/<device>` ; le mode à distance : `POST /api/machines/<device>/remote`, **code PIN à chaque fois**, la machine réveillée d'abord si elle dort (après un arrêt, pas de session Windows : la mettre en veille).
- **Points** : serveur : `cpu`, `load`, `ram`, `ram_used`, `ram_total`, `swap`, `cpu_temperature`, `disk_temperature`, `net_down`, `net_up`, `uptime`, `cores`. Ordinateur : `power` (Control) et, avec l'agent, `agent`, `cpu`, `cpu_temperature`, `ram…`, `gpu_load`, `gpu_temperature`, `gpu_memory…`, `gpu_power`, `disk`, `net…`, `uptime`, `claude_app`, `codex_app` ; boutons `restart`, `sleep` (Control).
- **Disques et conteneurs de l'hôte** : un script côté hôte (non fourni ici, lancé chaque minute par cron) écrit `data/infra.json`, servi par `/api/infra`. Moli ne tient pas le socket Docker.
- **Tests** : `/proc` et `hwmon` sur fichiers écrits par les tests, table ARP, jeton et ordres de l'agent (`agents.rs`).

## `helpers` : aides de la maison (`crates/moli-helpers`)

- **Couvre** : les valeurs que la maison garde pour elle, comme les `input_select` /
  `input_boolean` / `input_number` / `input_text` de HA : mode de la maison, alarme active,
  budget… Chaque aide est un appareil `<instance>:<id>` avec un point inscriptible :
  `state` (choix, `select`), `on` (interrupteur, `switch`), `value` (`number`, `text`).
- **Configuration** : `[[driver.options.helper]]` avec `id` (jamais renommé), `name`,
  `kind`, `options` (choix), `min`/`max`/`step` (nombre), `initial`, `room` (facultatif).
- Une commande devient la nouvelle valeur (garde et journal comme pour tout appareil) ; la
  valeur survit aux redémarrages (cache d'état) ; une aide jamais vue démarre à `initial`.
- Exemple : une instance `maison` avec `mode_maison` (Normal, Absent, Nuit, Vacances),
  `alarme_active`, `budget_elec_mensuel`, aux mêmes noms et valeurs que les `input_*` de HA
  qu'elles remplacent.

## `lumieres` : luminaires (`crates/moli-lights`, D12)

Pilote interne, lancé par Moli dès que `moli.toml` déclare un `[[fixture]]` (pas de
`[[driver]]`, l'id `lumieres` est réservé). Un luminaire réunit des ampoules (`bulbs`, ids
d'appareils) et/ou le relais qui les alimente (`power`, point `appareil/clé`) en un appareil
`lumieres:<id>` : `on` ✎, `powered` (sous tension : relais allumé et au moins une ampoule qui
répond), `brightness` ✎ (%), `color_temp` ✎ (mireds, ce que toutes les ampoules acceptent),
`color` ✎. Ses `members` = ampoules + relais : la garde juge un ordre au luminaire sur leurs
pièces ; il commande ensuite les membres en origine `system` (journal : `luminaire « Nom »`).

- **Lecture** : chaque événement d'un membre recalcule l'état (une ampoule injoignable n'est
  jamais allumée ; le luminaire est allumé si une ampoule joignable l'est et que le relais
  n'est pas coupé). Membres de toute marque, par sens (`OnOff`, `Brightness` en % ou sur 254,
  `ColorTemp`, `Color` texte ; « ON »/« OFF » ou booléen).
- **Ordres** (fonction pure `plan`, testée) : éteindre → les ampoules joignables, le relais
  seulement si aucune ne répond ; allumer ou régler → le relais d'abord s'il est coupé
  (réponse dès qu'il a obéi, puis les ampoules réglées en tâche de fond quand elles
  reviennent, 15 s au plus), sinon les ampoules (allumées puis réglées) ; aucune ampoule
  joignable sans relais → refus « coupée à l'interrupteur ».

## `presence` : qui est à la maison (`crates/moli-presence`)

- **Couvre** : la présence de chaque personne d'après le Wi-Fi de son téléphone, en local
  (sans appli ni cloud), comme les trackers `ping`/`nmap` de HA.
- **Protocole** : toutes les `every` s (60), un datagramme UDP vers chaque adresse du réseau
  (`network`, /24 à /30), puis lecture de `/proc/net/arp` (table des voisins de l'hôte :
  Moli est en réseau `host`) ; présent dès qu'une adresse Wi-Fi de la personne répond, absent
  après `away_after` min (10) sans signe. Rien n'est déclaré absent pendant ce délai au
  démarrage.
- **Configuration** : `[[driver.options.person]]` avec `id`, `name`, `macs` (adresses Wi-Fi
  des téléphones ; iPhone : adresse privée « Fixe » pour le réseau de la maison).
- **Points** : `home` (binaire, sémantique occupation), lecture seule. **Où est chacun** : l'appareil `personnes:<id>` d'une personne (serveur, `whereabouts.rs`) prend ce `home` quand aucun téléphone de l'appli n'a parlé (l'appli garde la priorité : elle connaît la position) ; à la maison par le Wi-Fi, la zone est la zone maison, sans position. L'`id` de la personne doit être le même ici et dans le carnet des personnes.
- **Machines** : `[[driver.options.machine]]` avec `id`, `name`, `ip` (sur le réseau déclaré) : appareil « Machine » (`description` = son adresse), point `online` (allumée tant qu'elle répond, éteinte après deux relevés sans réponse). C'est l'équivalent de l'intégration `ping` de HA pour un ordinateur.

## `netatmo` : chauffage Netatmo Energy (`crates/moli-netatmo`)

- **Couvre** : thermostat connecté (`NATherm1`), vannes de radiateur (`NRV`), leur relais
  (`NAPlug`), OpenTherm (`OTH`, `OTM`). Le relais n'a pas d'interface locale exploitable :
  **API cloud officielle** (`api.netatmo.com`), avec l'app de la personne. Mode d'emploi pour
  elle (création de l'app pas à pas) : `integrations/netatmo/README.md`.
- **Connexion** (modèle d'Alexa) : `client_id` et `client_secret` de l'app au coffre de
  l'instance, par la carte « Chauffage Netatmo » de Système (`PUT /api/integrations/netatmo-app`,
  humain seulement ; le pilote regarde le coffre toutes les 5 s) ou par
  `moli-os secrets set <instance> client_id|client_secret` (tube, puis redémarrage). Puis OAuth2
  *authorization code* : la carte ouvre `oauth2/authorize` (scopes `read_thermostat
  write_thermostat`, `state` aléatoire, `redirect_uri` = option, défaut
  `http://localhost/moli-netatmo`, à déclarer dans l'app) ; la personne colle l'adresse de
  retour (ou le code seul) dans le point `sign_in` du compte ; le pilote vérifie le `state`,
  échange le code (`oauth2/token`) et range `refresh_token`. Statut `waiting` traduit tant que
  ce n'est pas fait (`pilotes.netatmo.app_a_creer`, `pilotes.netatmo.a_connecter`).
- **Jetons** : accès renouvelé 5 min avant sa fin (3 h) et une fois de plus si Netatmo le
  refuse (codes 2 et 3) ; Netatmo fait **tourner** le refresh token : le nouveau est rangé au
  coffre avant tout usage. `invalid_grant` → refresh token oublié, nouvelle autorisation
  demandée ; `invalid_client` → statut `app_refused`, attente de nouvelles clés.
- **Quotas** : `homestatus` toutes les `poll_seconds` (300, 120 au moins), `homesdata` au
  démarrage puis toutes les 15 min (une pièce ou un module renommé dans l'appli suit), après
  chaque changement de planning, et quand le tableau de bord lit les plannings alors que la
  dernière lecture a plus d'une minute ; jamais deux requêtes à moins de 1 s ; quota atteint
  (code 26 ou HTTP 429) : silence de 1 min doublé jusqu'à 30 min, rien ne part pendant ;
  erreur réseau : relecture espacée (×2 jusqu'à 30 min).
- **Appareils** : le compte (`status` : `app_missing`, `sign_in`, `connecting`, `connected`,
  `quota`, `error`, `app_refused` ; `sign_in_url`, `redirect_uri`, `sign_in` ✎) ; une **pièce
  chauffée** par pièce Netatmo ayant thermostat ou vanne (`native_room` = son nom : la garde
  des pièces protégées s'applique) : `temperature`, `setpoint` ✎ (7 à 30 °C, pas 0,5 ; bornes
  vérifiées par le hub et le pilote), `setpoint_mode` ✎ (seul `schedule` s'écrit : retour au
  planning), `heating` (`heating_power_request` > 0, ou chaudière du thermostat) ; la
  **maison** : `mode` ✎ (`schedule`, `away`, `hg`, lu d'après les pièces), `members` = ses
  pièces (la garde les vérifie toutes), `schedule` ✎ (énumération des noms de plannings,
  le planning `selected`) ; `setpoint_end` (ms) sur chaque pièce, fin de la consigne
  manuelle ; chaque **module** : `reachable`, `rf_signal` (dBm), et pour thermostat et vannes
  `battery`, `battery_low`, `battery_voltage` (mV).
- **Plannings** (`src/schedule.rs`) : lus dans `homesdata` (`schedules[]` de type `therm` :
  `id`, `name`, `selected`, `hg_temp`, `away_temp`, `zones[]` avec
  `rooms[].therm_setpoint_temperature`, `timetable[]` `{zone_id, m_offset}`, minutes depuis
  lundi 0 h). L'appareil maison fournit un **service** (`moli_runtime::service`, voir
  [api.md](api.md)) : `schedules` (lecture : `{home, rooms, active, schedules:[{id, name,
  selected, default, hg_temp, away_temp, zones:[{id, name, type, rooms:[{id, temp}]}],
  timetable:[{zone, start}]}]}`), `sync` (même forme avec `id` → `synchomeschedule`),
  `create` (sans `id` → `createnewhomeschedule`), `activate` (`{id}` → `switchhomeschedule`).
  Validation stricte avant envoi (`Draft::parse`) : nom 1–60 (zone : 0–60), températures
  7–30 par 0,5, zones distinctes de type 0–8, pièces connues, chaque pièce chauffée dans
  chaque zone, ≤ 20 zones, ≤ 1 000 créneaux, premier à 0, strictement croissants, < 10 080,
  zones référencées existantes. Corps **JSON** (`zones` et `timetable` en tableaux, comme
  Netatmo les lit), les autres ordres restent en formulaire. Les demandes passent par la
  boucle du pilote (file de 4, une à la fois, espacées comme le reste), puis `homesdata` est
  relu : la réponse est ce que Netatmo garde.
- **Écritures** : `setpoint` → `setroomthermpoint` `mode=manual` avec `endtime` = maintenant +
  `setpoint_minutes` (option ; sans : durée de la maison dans l'appli Netatmo, sinon 3 h) ;
  `setpoint_mode=schedule` → `mode=home` ; `mode` → `setthermmode` sans fin. L'échéance du
  hub est regardée juste avant l'envoi : un ordre qui n'a pas pu partir dans les 5 s n'est
  jamais envoyé (`pilotes.netatmo.trop_tard`). Après un ordre réussi, l'état de la maison est
  relu aussitôt.
- **Tests** : fixtures anonymisées (`src/fixtures/`, plannings compris), rotation et
  expiration des jetons, quota, ordre tardif, espacement, correspondance des points, bornes,
  lecture des plannings, validation stricte, corps exact de `synchomeschedule` et
  `createnewhomeschedule`, formulaire de `switchhomeschedule`. Pas encore vérifié sur
  du vrai matériel ; essai prévu : lecture d'abord, puis une consigne sur une pièce neutre,
  jamais une chambre, la personne présente, remise sur `schedule` ensuite.

## `ecowitt` : station météo Ecowitt (`crates/moli-ecowitt`)

- **Couvre** : les passerelles et consoles Ecowitt qui ont l'envoi « Customized » (GW1100,
  GW1200, GW2000, GW3000…) et leurs capteurs : extérieur 7-en-1 (WS90, WS69/WH65, WS80, WS85),
  pluviomètre WH40, intérieur (la passerelle ou un WH25), thermo-hygromètres WH31 (canaux 1
  à 8). Écrit pour le kit **GW1210** (GW1200 + WS90). **Lecture seule.**
- **Protocole** : la passerelle **poste** (`POST`, formulaire `application/x-www-form-urlencoded`,
  unités impériales) toutes les `interval` s (60 par défaut) vers Moli ; Moli ne demande rien,
  aucun cloud. Le pilote écoute sur **son propre port** (49199 par défaut, celui d'aioecowitt),
  pas sur celui de l'API : la station ne sait pas s'authentifier, et rien ne doit l'exposer
  par le tunnel.
- **La porte** (`src/http.rs`, écrite à la main, bornée partout) : seulement les adresses du
  réseau de la maison (privées, lien local, la machine elle-même ; une autre est fermée avant
  de lire un octet), et celles de `allow` si la liste est donnée ; 4 connexions à la fois ; une
  requête par connexion, en-tête 8 Kio, corps 16 Kio annoncé par `Content-Length` (pas de
  `chunked`), 10 s en tout ; `POST <path>` seulement (`/` final facultatif ; la query est
  jetée sans être lue). Un `GET` (protocole Wunderground, qui met identifiant et mot de passe
  dans l'URL) : 405. Le journal ne cite jamais l'URL ni le corps : l'adresse, le statut, la
  raison, une fois par minute au plus.
- **Identité** : la passerelle se reconnaît à son `PASSKEY` (MD5 de sa MAC, pas un secret) :
  celui de l'option `passkey`, sinon le premier entendu depuis le démarrage (dit au journal,
  à recopier dans les options) ; un autre est refusé (403). Une instance = une station ; les
  appareils sont `<instance>:outdoor`, `:indoor`, `:ch1`…`:ch8`, déclarés au premier envoi
  qui les nomme, et redéclarés quand un nouveau point apparaît.
- **Configuration** :

```toml
[[driver]]
id = "meteo"
kind = "ecowitt"
[driver.options]               # tout est facultatif
# port = 49199
# listen = "0.0.0.0"
# path = "/data/report/"
# passkey = "<32 chiffres hexadécimaux>"
# allow = ["192.168.1.x"]
# name = "Station météo"
```

- **Points** (ceux que la station envoie ; un champ absent n'invente rien, un champ illisible
  vaut `null`) : extérieur `temperature`, `humidity`, `dew_point` (Magnus), `wind_speed`,
  `wind_gusts`, `wind_gusts_max` (km/h), `wind_direction`, `wind_direction_avg` (°),
  `raining`, `rain_rate` (mm/h), `rain_today`, `rain_event`, `rain_hour`, `rain_24h`,
  `rain_week`, `rain_month`, `rain_year`, `rain_total` (mm), `solar_radiation` (W/m²),
  `illuminance` (lx, estimée : W/m² ÷ 0,0079 comme aioecowitt), `uv_index`, `battery_low`
  (WH65), `battery_voltage` (WS90, WS80…), `capacitor_voltage` (supercondensateur du WS90),
  `rain_battery_voltage` (WH40) ; intérieur `temperature`, `humidity`, `pressure` (relative,
  hPa), `pressure_abs`, `battery_low` (WH25) ; canaux `temperature`, `humidity`,
  `battery_low` ; `vpd` (hPa) sur l'extérieur, `co2`, `co2_24h` (ppm) sur la console qui en a
  un. **Les autres capteurs Ecowitt**, chacun son appareil : `lightning` (WH57 :
  `lightning_distance` km, `lightning_count`, `lightning_last` instant en texte, `battery` %),
  `air` (WH45/WH46 : `temperature`, `humidity`, `co2`, `pm1`, `pm25`, `pm4`, `pm10` et leurs
  moyennes `_24h`, `battery`), `globe` (WN38 : `black_globe`, `wet_bulb_globe`,
  `battery_voltage`), `soil<n>` (WH51, 1-16 : `soil_moisture`, `battery_voltage`),
  `probe<n>` (WN34, 1-8 : `temperature`, `battery_voltage`), `leak<n>` (WH55, 1-4 : `leak`
  sémantique fuite d'eau, `battery`), `pm25_<n>` (WH41, 1-4 : `pm25`, `pm25_24h`,
  `battery`), `leaf<n>` (WN35, 1-8 : `leaf_wetness`, `battery_voltage`). Niveau de pile 0-5
  → % (6 = sur secteur : 100 %). Mêmes clés que le profil `open-meteo` pour ce qui veut dire
  la même chose.
  Pluie : l'auget (WH40, WH65) d'abord, sinon le piézo du WS90 (`*_piezo`).
- **Disponibilité** : `waiting` (« en attente de la station … ») jusqu'au premier envoi, puis
  `running` ; plus rien pendant 3 intervalles (3 min au moins) : appareils hors ligne et
  `waiting` « plus rien reçu de la station … », jusqu'au suivant.
- **Pas lus** (dits une fois au journal) : valeurs brutes des sondes de sol (`soilad<n>`, cachées
  aussi par HA), le piézo quand un auget est là, et tout capteur qu'Ecowitt sortirait ensuite.
  Seuls l'extérieur, la console et la foudre ont été vus dans de vrais envois ; les autres
  capteurs suivent les noms de champs d'aioecowitt, sans capture.
- **Tests** : `src/tests.rs` sur trois vrais envois (`integrations/ecowitt/fixtures/` :
  GW1200B des tests d'aioecowitt, GW2000A avec WS90 seul, GW2000A avec WH57 et champs vides ;
  PASSKEY fictifs) : conversions, piézo contre auget, champs non lus, canaux, valeurs
  illisibles, croissance des appareils, options ; le pilote complet sur une vraie socket
  (première passerelle adoptée, une autre refusée, commande refusée). `src/http.rs` : chemin,
  query jetée, 405, 404, 411, 413, 415, 431, corps tronqué, réseau de la maison seulement.
- **Non vérifié** : jamais tourné contre une vraie station. Le jour de l'installation :
  `integrations/ecowitt/onboarding.md`.

## `profile` : profils déclaratifs (`crates/moli-profile`)

Un seul pilote générique pour tout appareil HTTP décrit en TOML. Voir [profils.md](profils.md).

## Tests : où et comment

- Tout passe par `.\scripts\dev.ps1 sh scripts/check.sh` (fmt, clippy `-D warnings`, `cargo test --workspace`, dans Docker ; voir [exploitation.md](exploitation.md)). Une crate seule : `.\scripts\dev.ps1 cargo test -p moli-tuya`.
- Les tests de pilotes sont des tests unitaires purs (sans réseau), souvent sur des captures réelles : fixtures Z2M et Hue, réponses Reolink, Meross, Daikin, Moonraker.
- `crates/moli-net` : épinglage (premier certificat adopté puis exigé, empreinte `AB:CD…` normalisée ; le vérificateur ne fait que hacher les octets, aucun vrai certificat nécessaire) et corps bornés.
- `crates/moli-runtime/tests/hub.rs` couvre le contrat côté cœur : aller-retour de commande, refus, clés inconnues ignorées, pilote qui panique relancé, appareils étrangers refusés, identifiants (`secret`) refusés aux agents et jamais journalisés.
- `crates/moli-os/src/config.rs` vérifie que `moli.example.toml` est valide.
- Sur du vrai matériel : propriétés inoffensives, jamais dans une pièce protégée, état initial remis (voir `AGENTS.md`).

## Outil annexe : pièces depuis Home Assistant

`tools/home-assistant/ha-areas-import.py` lit (en lecture seule) les registres de pièces et
d'appareils de HA, retrouve chaque appareil Moli par identité (identifiants Z2M, Hue,
Tuya…, ou MAC), et propose `room = <pièce HA>` pour les appareils **sans pièce** (ni étiquette,
ni pièce native). Il ne déplace jamais rien. Sans argument : plan à blanc ; `--apply` :
écrit les étiquettes via `PUT /api/labels/<id>` (origine `cli`) sur `127.0.0.1:8790`.

## Tableau récapitulatif

« Vérifié » = le pilote a tourné contre ce modèle réel (au moins en lecture) ; « pas encore »
= écrit d'après le protocole documenté, jamais vu répondre.

| Pilote | Crate | Protocole | Écriture possible | Vérifié sur du vrai matériel |
|---|---|---|---|---|
| `z2m` | `moli-z2m` | MQTT local (Zigbee2MQTT) | oui, selon les `exposes` | Zigbee2MQTT (appareils variés) |
| `hue` | `moli-hue` | HTTPS CLIP v2 + SSE, local, épinglé | oui : lumières, pièces ; zones non | pont Philips Hue (CLIP v2) |
| `tuya` | `moli-tuya` | TCP 6668 chiffré 3.3/3.4/3.5, UDP 6666/6667/7000 ; cloud en lecture | oui : DP booléens, entiers, enum (local seulement) | prises Tuya (local, écriture comprise) ; capteurs sur pile et passerelles (cloud) |
| `reolink` | `moli-reolink` | HTTPS API locale, épinglé (X.509 v1) | non (+ images) | Reolink Home Hub (caméras, sonnette) |
| `ring` | `moli-ring` | HTTPS, API cloud de l'appli Ring (non officielle), notifications push (FCM) | mode du lieu, projecteur, sirène (`control`), détection de mouvement | en service (sonnette et caméras sur batterie, un seul lieu) ; images, modes et notifications push rejoués, à vérifier chez la personne |
| `sonos` | `moli-sonos` | UPnP/SOAP HTTP 1400 ; annonces en WebSocket TLS 1443 | oui : lecture, volume, sourdine, annonces | Sonos Beam |
| `alexa` | `moli-alexa` | HTTPS, interface de l'appli Alexa (non officielle) | oui : lecture, volume, musique, phrases, annonces, commandes | Echo Dot, Spot, Show 5 et groupes (lecture partielle, en cours) |
| `philips` | `moli-philips` | JointSpace HTTPS 1926, digest, WoL ; Android TV Remote, Cast | oui : alimentation, volume, sourdine, Ambilight, touches, appli | Philips Google TV (lecture) |
| `androidtv` | `moli-androidtv` | Android TV Remote TLS 6466, appairage polo TLS 6467, Cast TLS 8009, WoL | oui : alimentation, volume (par appuis), sourdine, touches, appli, texte, lecture | pas encore (cible : TCL Google TV) |
| `hisense` | `moli-hisense` | MQTT TLS 36669 (la télé), épinglé, certificat client ; UPnP 38400 ; WoL | oui : alimentation, volume, sourdine, source, appli, touches | pas encore (cible : Hisense VIDAA du salon) |
| `orange` | `moli-orange` | HTTP local 8080 | oui : alimentation, touches | décodeur Sagem WHD95 (lecture) |
| `frigate` | `moli-frigate` | MQTT + HTTP interne 5000 | oui : détection, enregistrement, instantanés | Frigate |
| `bambu` | `moli-bambu` | MQTT TLS 8883, épinglé | lumière, `control` (humain pour un agent) | pas encore (cible : Bambu Lab A1) |
| `moonraker` | `moli-moonraker` | HTTP local 7125 | lumière, `control` (humain pour un agent) | Snapmaker U1 |
| `tapo` | `moli-tapo` | HTTP 80 + KLAP v2 | oui : tout | pas encore (cible : Tapo L530) |
| `igd` | `moli-igd` | UPnP IGD (SSDP + SOAP) | non | Livebox |
| `tahoma` | `moli-tahoma` | HTTPS local, événements relevés | oui | box TaHoma, volets io (lecture et ordres) |
| `netatmo` | `moli-netatmo` | HTTPS, API cloud officielle (OAuth2) | consigne d'une pièce, retour au planning, mode de la maison, planning suivi ; plannings modifiés et créés (humain seulement) | pas encore (cible : thermostat et vannes Netatmo) |
| `ipp` | `moli-ipp` | IPP 2.0 HTTP 631 | identifier, annuler, imprimer (tableau de bord) | Canon MG3600 |
| `host` | `moli-host` | /proc, /sys ; WoL ; agent HTTP sortant | allumer, éteindre, veille, Claude et Codex pour le téléphone (PIN) | hôte Linux ; PC Windows avec l'agent |
| `presence` | `moli-presence` | UDP + table ARP de l'hôte | non | téléphones sur le Wi-Fi |
| `phones` | `moli-phones` | rapports HTTP de l'appli (jeton) | `notify` (notification) | iPhone (appli Moli) |
| `telegram` | `moli-telegram` | HTTPS, API des bots | `notify` (message) | oui (API des bots) |
| `ecowitt` | `moli-ecowitt` | HTTP local reçu (la passerelle poste, port 49199) | non | pas encore (cible : Ecowitt GW1200 + WS90) |
| `profile` | `moli-profile` | HTTP/HTTPS GET, Meross signé | oui si le profil déclare `[[write]]` (Daikin) | Daikin BRP069 (lecture), Meross EM06, Open-Meteo, Tempo, iopool EcO (voir [profils.md](profils.md#les-profils-du-catalogue)) |
| `helpers` | `moli-helpers` | aucun (valeurs gardées par Moli) | oui | sans objet |
| `lumieres` (interne) | `moli-lights` | aucun (lit et commande d'autres appareils via le hub) | oui | ampoules Hue derrière un relais |
