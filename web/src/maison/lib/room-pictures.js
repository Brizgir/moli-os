import bain from '../pieces/bain.webp';
import bureau from '../pieces/bureau.webp';
import chambre from '../pieces/chambre.webp';
import chambre2 from '../pieces/chambre-2.webp';
import cuisine from '../pieces/cuisine.webp';
import entree from '../pieces/entree.webp';
import garage from '../pieces/garage.webp';
import porte from '../pieces/porte.webp';
import salon from '../pieces/salon.webp';

const BY_ICON = {
  'sofa-outline': salon,
  tv: salon,
  'bed-outline': chambre,
  'bed-king-outline': chambre,
  'silverware-fork-knife': cuisine,
  'shower-head': bain,
  'desk-lamp': bureau,
  computer: bureau,
  book: bureau,
  door: entree,
  car: garage,
  'home-roof': garage,
};

/** The picture of a room, from its icon (its name tells two alike apart);
 *  null: this kind of room has none. */
export function pictureOf({ name = '', icon = null }) {
  const picture = BY_ICON[icon] ?? null;
  if (picture === entree && /porte|perron|front door|porch/i.test(name)) return porte;
  if (picture === chambre && /\d|ami|enfant|guest|kid/i.test(name)) return chambre2;
  return picture;
}
