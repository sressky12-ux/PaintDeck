// 資產共用的角色判定。手選值只有一個；空值表示自動，不是女性。
export function genderTag(v) {
  if (typeof v !== "string") return "";
  const key = v.trim().toLowerCase();
  if (["1boy","male","m","男","男性","男角"].includes(key)) return "1boy";
  if (["1girl","female","f","女","女性","女角"].includes(key)) return "1girl";
  return "";
}

export function manualGender(d) {
  if (!d) return "";
  for (const k of ["cast_gender","gender","sex"]) if (Object.hasOwn(d,k)) return genderTag(d[k]);
  return "";
}
export function genderLabel(g) {
  return g === "1boy" ? "男角" : g === "1girl" ? "女角" : "未指定";
}
export function genderCode(g) {
  return g === "1boy" ? "m" : g === "1girl" ? "f" : "";
}
const known = list => new Set(list.map(genderTag).filter(Boolean));
export function inferredGender(d) {
  const f = d?.spec?.fields?.sex;
  const cues = known([f?.zh, f?.en, ...(Array.isArray(f?.tags) ? f.tags : [])]);
  if (cues.size) return cues.size === 1 ? [...cues][0] : "";
  const tags = known(Array.isArray(d?.tags_anima) ? d.tags_anima : []);
  return tags.size === 1 ? [...tags][0] : "";
}
export const characterGender = d => manualGender(d) || inferredGender(d);
export function actorTags(d, gender = characterGender(d)) {
  const tags = (Array.isArray(d?.tags_anima) ? d.tags_anima : []).map(t=>String(t).trim()).filter(Boolean);
  return gender && tags.length ? [gender, ...tags.filter(t=>!/^1(?:boy|girl)$/i.test(t))] : tags;
}
export function sexField(sex, original = {}) {
  const g = genderTag(sex);
  if (!g) return original;
  const tags = Array.isArray(original.tags) ? original.tags.filter(t => !genderTag(t)) : [];
  return { zh:g==="1boy"?"男性":"女性", en:g==="1boy"?"male":"female", tags:[g,...tags] };
}
