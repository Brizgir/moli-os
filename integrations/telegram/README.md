# Telegram

- Un appareil « Telegram » avec un point `notify` (texte, écriture) : Moli envoie le texte aux
  `chats` configurés, par l'API des bots, en HTTPS, sans relais.
- Canal « Telegram » des automatismes = une commande sur ce point (journalisée, au nom de
  l'automatisme).
- Image jointe : avec l'`image` d'une caméra dans le nœud `notify`, le message part en photo
  (`sendPhoto`, 10 Mo au plus), le texte en légende ; plus long que 1 024 caractères (limite d'une
  légende), il suit la photo dans un message à part. Une photo refusée ne retient jamais le texte.
  Le message avec photo part à côté de la file du pilote (jusqu'à 30 s) : l'ordre est répondu dès
  qu'il est accepté, un échec est dit à la maison. Formulaire `moli_net::multipart` (séparateur
  tiré au hasard, type d'image d'une liste fixe).
- Réglage depuis la page Système (`moli_telegram::Setup`), quand `moli.toml` n'a pas de pilote
  `telegram` : une personne colle le jeton (coffre chiffré, `telegram/token`), puis ouvre sur son
  téléphone un lien `t.me/<bot>?start=<code>`. Le code (128 bits au hasard) sert une fois, quinze
  minutes ; qui le renvoie au bot, en conversation privée, est prévenu ensuite
  (`telegram/chats`, dix au plus). Un groupe est ignoré. Moli ne lit ce qu'on écrit au bot que
  pendant ces quinze minutes. Sans réglage, aucun pilote ne tourne.
- Réglage par fichier : le jeton n'est jamais dans `moli.toml`, un gestionnaire de secrets → fichier tmpfs monté en
  lecture seule (`token_file`, par défaut `/run/secrets/telegram.token`).
- Envoi vérifié en vrai avec un bot et un destinataire (réglage par fichier) ; pas encore le
  réglage depuis la page Système ni l'envoi d'une photo.
- Reste : la réception (parler à Moli depuis Telegram) n'est pas faite.
