import type { IconName } from "../design/DesignIcon.svelte";

export type DomainTool = "accounts" | "limits" | "admins" | "aliases" | "traffic" | "rules" | "dns";

/** 도메인 상세의 관리 메뉴. 머리글 탭과 관리 타일이 같은 순서·이름을 쓴다. */
export function domainTools(serverAdmin: boolean): { id: DomainTool; label: string; icon: IconName }[] {
  return [
    { id: "accounts", label: "accounts", icon: "accounts" },
    ...(serverAdmin
      ? [
          { id: "limits", label: "domainLimits", icon: "limits" },
          { id: "admins", label: "domainAdmins", icon: "admins" },
        ] as const
      : []),
    { id: "aliases", label: "aliases", icon: "aliases" },
    { id: "traffic", label: "domainTraffic", icon: "queue" },
    { id: "rules", label: "senderRules", icon: "rules" },
    { id: "dns", label: "dnsTitle", icon: "dns" },
  ];
}
