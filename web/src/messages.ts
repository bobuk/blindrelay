// What a device and a daemon say inside the session
// (crates/blindrelay/src/envelope.rs, crates/blindrelay/src/noise.rs).

// This package speaks API 1: base `subscribe` only. The daemon speaks API 2, whose
// `resubscribe` and `subscribed` go only between two API 2 peers, so it never sends
// `subscribed` here.
export const API_VERSION = 1;
export const KIND_PAIR = 'P'.charCodeAt(0);
export const KIND_SESSION = 'S'.charCodeAt(0);

export interface Hello1 {
  ts: number;
  nonce: string;
  offer?: string;
  name?: string;
  kind?: string;
}

export type DeviceMsg =
  | { t: 'hello'; api: number }
  | { t: 'request'; id: number; method: string; path: string; body?: unknown }
  | { t: 'subscribe'; after: number };

export type DaemonMsg =
  | { t: 'welcome'; api: number; device: string; name?: string }
  | { t: 'response'; id: number; status: number; body: unknown }
  | { t: 'event'; seq: number; data: unknown }
  | { t: 'revoked' }
  | { t: 'refused'; reason: string };

export interface ApiResponse<T = unknown> {
  status: number;
  body: T;
}

export interface ApiEvent {
  seq: number;
  data: unknown;
}
