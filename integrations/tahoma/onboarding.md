# Onboarding : Somfy TaHoma

1. Déclarer `kind = "tahoma"` (id `tahoma` conseillé ; les secrets sont rangés sous l'id de
   l'instance, ne jamais le renommer), sans option ; `moli-os check-config`, redémarrer. Le statut
   du pilote dit l'étape qui manque.
2. « Mode développeur éteint » : la personne l'active dans l'appli TaHoma (README, étape 1).
3. « Créer un jeton » : elle le crée dans l'appli et le colle **elle-même** dans Système → carte
   TaHoma. **Ne jamais demander le jeton dans le chat.**
4. Le statut passe à `running`. Comparer la liste des volets et leur ouverture avec l'appli TaHoma,
   en lecture.
5. Avec la personne, donner sa pièce à chaque volet, **avant tout essai** : sans pièce, un volet de
   chambre n'est pas gardé.
6. La personne présente et d'accord : un essai sur un volet d'une pièce neutre (jamais une chambre
   ni une pièce protégée), puis le remettre où il était.
