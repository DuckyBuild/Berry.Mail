<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import CertificateEnrollment from "./CertificateEnrollment.svelte";
  import type { DailyTraffic } from "../design/Widgets/TrafficTable.svelte";
  import TrafficPanel from "../design/Widgets/TrafficPanel.svelte";
  import QueueSummary, { type QueueTotals } from "../design/Widgets/QueueSummary.svelte";
  import MetricList from "../design/Widgets/MetricList.svelte";
  import { formatBytes, formatUnit } from "../services/format";
  import { onMount } from "svelte";
  import { api, ApiError } from "../services/api";
  import Button from "../design/DesignButton.svelte";
  import Card from "../design/DesignCard.svelte";
  import Badge from "../design/DesignBadge.svelte";
  import Meter from "../design/DesignMeter.svelte";

  let {
    t,
    lang,
    busy,
    queue,
    expired,
  }: {
    t: (s: string) => string;
    lang: string;
    busy: boolean;
    queue: () => void;
    expired: () => void;
  } = $props();
  type TlsStatus = "current" | "expiring" | "expired" | "not_yet_valid";
  type Snapshot = {
    enrollment_available:boolean;
    acme: {
      staging: boolean; hostnames: string[]; http_challenge_address: string | null;
      renewal: { state: "renewing" | "issuing" } | { state: "retry" | "scheduled"; at: number };
    } | null;
    dashboard_tls: { expires_at: number; status: TlsStatus } | null;
    available_disk_bytes: number | null;
    runtime: {
      version: string;
      uptime_seconds: number;
      process_cpu_percent: number | null;
      resident_memory_bytes: number | null;
      smtp_connections: number;
      imap_connections: number;
    };
    server: {
      domains: number;
      accounts: number;
      mailbox_bytes: number;
      daily_traffic: DailyTraffic[];
      queue: QueueTotals;
    };
  };
  const tlsTones = { current: "success", expiring: "warning", expired: "danger", not_yet_valid: "danger" } as const;
  let snapshot = $state<Snapshot | null>(null),
    updated = $state<Date | null>(null),
    error = $state(""),
    loading = $state(false);
  let active = false;
  async function refresh() {
    if (!active || loading) return;
    loading = true;
    try {
      const data = await api<Snapshot>("statistics/overview");
      if (active) {
        snapshot = data;
        updated = new Date();
        error = "";
      }
    } catch (e) {
      if (!active) return;
      if (e instanceof ApiError && (e.status === 401 || e.status === 403)) {
        snapshot = null;
        expired();
        return;
      }
      error = "overviewUnavailable";
    } finally {
      if (active) loading = false;
    }
  }
  onMount(() => {
    active = true;
    const whenVisible = () => {
      if (!document.hidden) void refresh();
    };
    whenVisible();
    const timer = window.setInterval(whenVisible, 15000);
    document.addEventListener("visibilitychange", whenVisible);
    return () => {
      active = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", whenVisible);
    };
  });
  function uptime(seconds: number) {
    const parts = [];
    for (const [name, divisor] of [
      ["day", 86400],
      ["hour", 3600],
      ["minute", 60],
      ["second", 1],
    ] as const) {
      const value = Math.floor(seconds / divisor);
      seconds %= divisor;
      if (value || (!parts.length && divisor === 1))
        parts.push(formatUnit(value, name, lang));
      if (parts.length === 2) break;
    }
    return parts.join(" ");
  }
  const count = (value: number) => value.toLocaleString(lang);
  const known = <T,>(value: T | null, show: (v: T) => string) => value === null ? t("overviewUnknown") : show(value);
  const serverMetrics = $derived(snapshot ? [
    [t("domains"), count(snapshot.server.domains)],
    [t("accounts"), count(snapshot.server.accounts)],
    [t("overviewMailbox"), formatBytes(snapshot.server.mailbox_bytes, lang)],
  ] : []);
  const connections = $derived(snapshot ? [
    ["SMTP", count(snapshot.runtime.smtp_connections)],
    ["IMAP", count(snapshot.runtime.imap_connections)],
  ] : []);
  const cpu = $derived(snapshot?.runtime.process_cpu_percent ?? null);
</script>

<div class="stack overview">
  <PageTitle title={t("dashboardMenu")}/>
  {#if error}<p class="alert" role="alert"><span aria-hidden="true">!</span>{t(error)}</p>{/if}
  {#if snapshot}
    <div class="metrics">
      <MetricList icon="dns" title={t("overviewMailServer")} rows={serverMetrics}/>
      <MetricList icon="connections" title={t("overviewConnections")} rows={connections}/>
    </div>
    <div class="cards">
      <TrafficPanel days={snapshot.server.daily_traffic} {lang} {t}/>
      <Card icon="monitor" title={t("overviewSystem")} subtitle={t("eyebrowSystem")}>
        <dl class="facts">
          <div class="row"><dt>{t("overviewVersion")}</dt><dd>{snapshot.runtime.version}</dd></div>
          <div class="row"><dt>{t("overviewUptime")}</dt><dd>{uptime(snapshot.runtime.uptime_seconds)}</dd></div>
          <div class="row tls"><dt>{t("overviewDashboardTls")}</dt><dd>{#if snapshot.dashboard_tls}
            {@const expiry = new Date(snapshot.dashboard_tls.expires_at * 1000)}
            <Badge tone={tlsTones[snapshot.dashboard_tls.status]}>{t("tlsValidity_" + snapshot.dashboard_tls.status)}</Badge>
            <time datetime={expiry.toISOString()} title={expiry.toLocaleString(lang)}>{expiry.toLocaleString(lang, {dateStyle:"short", timeStyle:"short"})}</time>
          {:else}{t("overviewUnknown")}{/if}</dd></div>
          <div class="row"><dt>{t("acmeMode")}</dt><dd>
            {t(snapshot.acme ? (snapshot.acme.staging ? "acmeStaging" : "acmeProduction") : "acmeOff")}
          </dd></div>
          {#if snapshot.acme}
            <div class="row"><dt>{t("acmeNames")}</dt><dd>{snapshot.acme.hostnames.join(", ")}</dd></div>
            {#if snapshot.acme.http_challenge_address}
              <div class="row"><dt>{t("acmeHttp")}</dt><dd>{snapshot.acme.http_challenge_address}</dd></div>
            {:else}
              <div class="row"><dt>{t("acmeValidation")}</dt><dd>{t("acmeDnsHook")}</dd></div>
            {/if}
            <div class="row"><dt>{t("acmeRenewal")}</dt><dd>
              {t("acme_" + snapshot.acme.renewal.state)}
              {#if "at" in snapshot.acme.renewal}
                <time datetime={new Date(snapshot.acme.renewal.at * 1000).toISOString()}>{new Date(snapshot.acme.renewal.at * 1000).toLocaleString(lang)}</time>
              {/if}
            </dd></div>
          {/if}
          <div class="row cpu"><dt>{t("overviewCpu")}</dt><dd class="metered">
            {known(cpu, v => (v / 100).toLocaleString(lang, { style: "percent", maximumFractionDigits: 1 }))}
            {#if cpu !== null}<Meter value={cpu} max={100}/>{/if}
          </dd></div>
          <div class="row"><dt>{t("overviewResidentMemory")}</dt><dd>{known(snapshot.runtime.resident_memory_bytes, v => formatBytes(v, lang))}</dd></div>
          <div class="row"><dt>{t("overviewFreeDisk")}</dt><dd>{known(snapshot.available_disk_bytes, v => formatBytes(v, lang))}</dd></div>
        </dl>
        {#if snapshot.enrollment_available}<CertificateEnrollment {t} {refresh} {expired} previous={snapshot.acme}/>{/if}
      </Card>
      <Card icon="queue" title={t("mailQueue")} subtitle={t("eyebrowQueue")}>
        {#snippet actions()}<Button variant="secondary" disabled={busy} onclick={queue}>{t("mailQueue")}</Button>{/snippet}
        <QueueSummary totals={snapshot.server.queue} {lang} {t}/>
      </Card>
    </div>
  {:else if loading}
    <!-- The shared loading indicator is shown while the request is pending. -->
  {/if}
  {#if updated}<div class="updated">
      <span class="live" class:stale={!!error} aria-hidden="true"></span>
      <time datetime={updated.toISOString()}>{updated.toLocaleString(lang)}</time>
      <span>{t("overviewUpdated")}</span>
    </div>{/if}
</div>

<style>
  .overview {
    gap: var(--space-xl);
  }
  .updated {
    display: flex;
    justify-content: center;
    min-width: 0;
    align-items: center;
    gap: var(--space-xs) var(--space-sm);
    color: var(--color-text-secondary);
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  .updated time {
    flex: none;
    font-family: inherit;
    white-space: nowrap;
  }
  time {
    font-variant-numeric: tabular-nums;
  }
  .live {
    flex: none;
    width: var(--space-sm);
    height: var(--space-sm);
    border-radius: var(--radius-full);
    background: var(--color-success);
    animation: pulse calc(var(--motion-slow) * 6) var(--easing-standard) infinite;
  }
  .live.stale {
    background: var(--color-danger);
    animation: none;
  }
  @keyframes pulse {
    50% { opacity: var(--state-disabled); }
  }
  @media (prefers-reduced-motion: reduce) {
    .live { animation: none; }
  }
  .alert {
    display: flex;
    align-items: center;
    gap: var(--space-sm);
    margin: 0;
    padding: var(--space-md) var(--space-lg);
    border: var(--size-border) solid var(--color-danger);
    border-radius: var(--radius-md);
    color: var(--color-danger);
  }
  .alert span {
    display: grid;
    place-items: center;
    width: var(--size-icon);
    height: var(--size-icon);
    border-radius: var(--radius-full);
    background: var(--color-danger);
    color: var(--color-on-danger);
    font-size: var(--text-caption-size);
    font-weight: var(--text-body-bold-weight);
  }
  .overview { container-type: inline-size; }
  .metrics {
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(0, 2fr);
    gap: var(--space-lg);
  }
  @container (max-width: 600px) {
    .metrics { grid-template-columns: minmax(0, 1fr); }
  }
  .cards {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--space-xl);
    align-items: start;
  }
  @media (max-width: 1024px) {
    .cards {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .facts {
    display: grid;
    margin: 0;
  }
  .facts .row {
    align-items: flex-start;
    padding-block: var(--space-sm);
    border-bottom: var(--size-border) solid var(--color-border);
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
  }
  .facts .row:last-child {
    border-bottom: 0;
  }
  .facts dt {
    flex: 1 1 calc(var(--space-xxxl) * 3);
    color: var(--color-text-secondary);
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
  }
  .facts dd {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-xs) var(--space-sm);
    margin: 0;
    font-weight: var(--text-body-bold-weight);
    font-variant-numeric: tabular-nums;
    text-align: end;
    max-width: 100%;
    overflow-wrap: anywhere;
  }
  .facts dd.metered {
    flex-wrap: nowrap;
    white-space: nowrap;
  }
  .facts .tls, .facts .tls dd { flex-wrap: nowrap; align-items: center; white-space: nowrap; }
  .facts .tls { min-width: 0; overflow-x: auto; }
  .facts .tls dt { flex: 1 0 auto; }
  .facts .tls dd { flex: none; max-width: none; }
  .facts .cpu { flex-wrap: nowrap; align-items: center; }
  .metered :global(.DesignMeter) {
    inline-size: calc(var(--space-xxxl) * 2);
  }
</style>
