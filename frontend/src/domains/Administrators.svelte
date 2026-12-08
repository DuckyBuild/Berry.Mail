<script module lang="ts">
  import { api, ApiError, type Page } from "../services/api";
  type Admin = { id: number; address: string };
  export type AdminPage = Page<Admin>;
  function path(domain: number) {
    return "domains/" + domain + "/administrators";
  }
  export function readAdmins(domain: number, after: number | null = null) {
    return api<AdminPage>(
      path(domain) + (after === null ? "" : "?after=" + after),
    );
  }
</script>

<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { untrack } from "svelte";
  import type { Domain } from "../services/domain-directory";
  import Button from "../design/DesignButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  let {
    domain,
    initial,
    t,
    act,
    busy,
    back,
  }: {
    domain: Domain;
    initial: AdminPage;
    t: (key: string) => string;
    act: (fn: () => Promise<void>) => Promise<void>;
    busy: boolean;
    back?: () => void;
  } = $props();
  let admins = $state(untrack(() => initial)),
    address = $state(""),
    notice = $state("");
  async function more() {
    const page = await readAdmins(domain.id, admins.next);
    admins = { items: [...admins.items, ...page.items], next: page.next };
  }
  async function grant() {
    notice = "";
    try {
      await api(path(domain.id), "POST", { address: address.trim() });
    } catch (e) {
      if (e instanceof ApiError && e.status === 404)
        throw new ApiError("adminMissing", 404);
      throw e;
    }
    address = "";
    notice = "adminGranted";
    admins = await readAdmins(domain.id);
  }
  async function revoke(admin: Admin) {
    if (
      !window.confirm(
        t("adminConfirm")
          .replace("{address}", () => admin.address)
          .replace("{domain}", () => domain.name),
      )
    )
      return;
    notice = "";
    await api(path(domain.id) + "/" + admin.id, "DELETE");
    admins = await readAdmins(domain.id);
    notice = "adminRevoked";
  }
</script>

<div class="stack">
  <PageTitle icon="admins" title={t("domainAdmins")}/>
  <strong>{domain.name}</strong>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      if (!busy && address.trim()) void act(grant);
    }}
  >
    <Field
      label={t("adminAddress")}
      type="email"
      bind:value={address}
      disabled={busy}
    />
    <Button type="submit" disabled={busy || !address.trim()}
      >{t("adminGrant")}</Button
    >
  </form>
  {#if notice}<div role="status">{t(notice)}</div>{/if}
  {#if !admins.items.length}<p>{t("adminEmpty")}</p>{/if}
  {#each admins.items as admin (admin.id)}
    <div class="row">
      <strong>{admin.address}</strong>
      <Button
        variant="secondary"
        disabled={busy}
        onclick={() => act(() => revoke(admin))}>{t("adminRevoke")}</Button
      >
    </div>
  {/each}
  <div class="actions">
    {#if admins.next !== null}<Button
        variant="secondary"
        disabled={busy}
        onclick={() => act(more)}>{t("loadMore")}</Button
      >{/if}
    {#if back}<Button variant="secondary" disabled={busy} onclick={back}
      >{t("back")}</Button
    >{/if}
  </div>
</div>
