export interface ReteachSelection { guideId: string; name: string; origin: string }
const key = 'siteguides.reteach';
export const reteachChanged = 'siteguides:reteach-change';
export function getReteachSelection(): ReteachSelection | null {
  try { return JSON.parse(sessionStorage.getItem(key) || 'null'); } catch { return null; }
}
export function selectReteach(guide: ReteachSelection | null) {
  if (guide) sessionStorage.setItem(key, JSON.stringify(guide));
  else sessionStorage.removeItem(key);
  window.dispatchEvent(new Event(reteachChanged));
}
