import { readonly, writable } from "svelte/store";

const pending = writable(0);
export const pendingRequests = readonly(pending);

export type Page<T, Cursor = number> = { items: T[]; next: Cursor | null };

export class ApiError extends Error {
  constructor(
    readonly code: string,
    readonly status: number,
  ) {
    super(code);
  }
}
export function api<T = void>(path: string, method?: string, data?: unknown): Promise<T>;
export async function api(
  path: string,
  method = "GET",
  data?: unknown,
): Promise<unknown> {
  pending.update(count => count + 1);
  try {
    return await request(path, method, data);
  } finally {
    pending.update(count => count - 1);
  }
}

async function request(path: string, method: string, data?: unknown): Promise<unknown> {
  let response: Response;
  try {
    response = await fetch("/api/" + path, {
      method,
      credentials: "same-origin",
      cache: "no-store",
      headers: {
        "X-RMail-Request": "1",
        ...(data === undefined ? {} : { "Content-Type": data instanceof Blob ? "application/octet-stream" : "application/json" }),
      },
      body: data === undefined ? undefined : data instanceof Blob ? data : JSON.stringify(data),
    });
  } catch {
    throw new ApiError("network", 0);
  }
  if (!response.ok) {
    const error = await response.json().catch(() => ({}));
    throw new ApiError(error.error ?? "network", response.status);
  }
  const body = await response.text();
  return body ? JSON.parse(body) : undefined;
}
