import { writable } from "svelte/store";
import type { Plan } from "./setupGuide";

const storageKey = "blueberry-mail.spf-confirmations";
function read(): Record<string,string> {
  try { return JSON.parse(localStorage.getItem(storageKey) ?? "{}") ?? {}; }
  catch { return {}; }
}
export const spfConfirmations = writable(read());
function signature(plan: Plan) {
  const ips = plan.records.filter(r => r.kind === "A" || r.kind === "AAAA").map(r => r.value).sort();
  return plan.delivery_mode !== "relay" && ips.length ? JSON.stringify([plan.domain, ...ips]) : "";
}
export function isConfirmed(values: Record<string,string>, id: number, plan: Plan) {
  const key = signature(plan);
  return !!key && values[id] === key;
}
export function confirmSenders(id: number, plan: Plan, checked: boolean) {
  spfConfirmations.update(current => {
    const next = {...current};
    const key = signature(plan);
    if (checked && key) next[id] = key;
    else delete next[id];
    try { localStorage.setItem(storageKey, JSON.stringify(next)); } catch { /* Keep the in-memory selection. */ }
    return next;
  });
}
