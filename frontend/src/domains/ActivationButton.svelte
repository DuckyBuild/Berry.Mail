<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import { api } from "../services/api";

  let { scope, id, name, active = $bindable(), busy, t, act, onDisabled }: {
    scope: "domains" | "accounts";
    id: number;
    name: string;
    active: boolean;
    busy: boolean;
    t: (key: string) => string;
    act: (fn: () => Promise<void>) => Promise<void>;
    onDisabled?: () => Promise<void>;
  } = $props();

  async function toggle() {
    const enabled = !active;
    if (!enabled) {
      const message = t(scope === "domains" ? "disableDomainPrompt" : "disableAccountPrompt");
      if (!window.confirm(message.replace("{name}", () => name))) return;
    }
    await api(scope + "/" + id, "PATCH", {active: enabled});
    active = enabled;
    if (!enabled) await onDisabled?.();
  }
</script>

<Button variant="secondary" disabled={busy} onclick={() => act(toggle)}>
  {scope === "domains"
    ? t(active ? "disableDomain" : "enableDomain")
    : t(active ? "disableAccount" : "enableAccount")}
</Button>
