# Onboarding : Telegram

## Depuis la page Système (le plus simple)

1. Dans Telegram, la personne écrit à @BotFather, envoie `/newbot` et choisit un nom.
2. Système → « Messages sur Telegram » → Régler : elle y colle le jeton **elle-même** (son code
   est demandé). Jamais dans la conversation avec un agent ; un jeton vu ailleurs se révoque
   (`/revoke`).
3. « M'écrire sur Telegram » → « Ouvrir Telegram », sur le téléphone à prévenir → « Démarrer ».
   Le bot répond « C'est bon ».

## Par le fichier de configuration

1. La personne crée le bot avec @BotFather (`/newbot`) et colle le jeton **directement dans
   le gestionnaire de secrets** de la maison, qui le livre au conteneur dans un fichier tmpfs
   (`token_file`, par défaut `/run/secrets/telegram.token`). Jamais de capture d'écran ni de
   copie dans la conversation : un jeton vu ailleurs se révoque (`/revoke`).
2. Elle écrit `/start` au bot (Telegram n'autorise un bot à écrire qu'après ça).
3. Son identifiant de discussion = son identifiant d'utilisateur Telegram (un nombre positif).
4. `[[driver]] kind = "telegram"`, `[driver.options] chats = [<id>]` ; redémarrer Moli (le
   pilote lit le jeton au démarrage).
5. Tester : une commande `notify` avec un texte court ; la page Système montre le bot.
