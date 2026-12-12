export interface ParsedQuickAddress {
  host: string;
  port: number;
  user: string;
  explicitUser: boolean;
  explicitPort: boolean;
}

/**
 * Parse `[user@]host[:port]`, `ssh://[user@]host[:port]`, `[user@][ipv6]:port`,
 * or `ssh [-p port] [-l user] [user@]host` into SSH endpoint parts.
 */
export function parseQuickConnectAddress(raw: string): ParsedQuickAddress | null {
  let s = raw.trim();
  if (!s) return null;

  let cliPort: number | null = null;
  let cliUser: string | null = null;

  if (/^ssh\s+/i.test(s)) {
    const tokens = s.slice(3).trim().split(/\s+/).filter(Boolean);
    const rest: string[] = [];
    for (let i = 0; i < tokens.length; i++) {
      const tok = tokens[i]!;
      if (tok === '-p' && i + 1 < tokens.length) {
        const p = parsePort(tokens[++i]!);
        if (p == null) return null;
        cliPort = p;
      } else if (tok.startsWith('-p') && tok.length > 2) {
        const p = parsePort(tok.slice(2));
        if (p == null) return null;
        cliPort = p;
      } else if (tok === '-l' && i + 1 < tokens.length) {
        cliUser = tokens[++i]!;
      } else if (tok.startsWith('-')) {
        return null;
      } else {
        rest.push(tok);
      }
    }
    if (rest.length !== 1) return null;
    s = rest[0]!;
  } else if (/^ssh:\/\//i.test(s)) {
    s = s.slice(6).replace(/\/.*$/, '');
    if (!s) return null;
  }

  if (/\s/.test(s) || /[\u0000-\u001f]/.test(s)) return null;

  let user: string | null = cliUser;
  let explicitUser = Boolean(cliUser);
  const atIdx = s.lastIndexOf('@');
  if (atIdx !== -1) {
    const u = s.slice(0, atIdx).trim();
    if (!u) return null;
    if (!explicitUser) {
      user = u;
      explicitUser = true;
    }
    s = s.slice(atIdx + 1);
  }
  if (!s) return null;

  let host = '';
  let port: number | null = cliPort;
  let explicitPort = cliPort !== null;

  if (s.startsWith('[')) {
    const closeIdx = s.indexOf(']');
    if (closeIdx <= 1) return null;
    host = s.slice(1, closeIdx);
    const tail = s.slice(closeIdx + 1);
    if (tail) {
      if (!tail.startsWith(':')) return null;
      const p = parsePort(tail.slice(1));
      if (p == null) return null;
      port = p;
      explicitPort = true;
    }
  } else {
    const firstColon = s.indexOf(':');
    const lastColon = s.lastIndexOf(':');
    if (firstColon !== -1 && firstColon === lastColon) {
      host = s.slice(0, firstColon);
      const p = parsePort(s.slice(firstColon + 1));
      if (p == null) return null;
      port = p;
      explicitPort = true;
    } else if (firstColon !== -1) {
      // Unbracketed IPv6 literal.
      host = s;
    } else {
      host = s;
    }
  }

  host = host.trim();
  if (!host || host.includes('/')) return null;

  return {
    host,
    port: port ?? 22,
    user: user || 'root',
    explicitUser,
    explicitPort,
  };
}

function parsePort(raw: string): number | null {
  if (!/^\d+$/.test(raw)) return null;
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null;
}

/**
 * True when the input carries explicit host/address syntax (IP/domain, `@`, `:port`,
 * `ssh://`, `ssh ...`, or `localhost`), so quick-connect remains visible even when
 * partial profile matches also appear.
 */
export function looksLikeQuickAddress(raw: string): boolean {
  const s = raw.trim();
  if (!parseQuickConnectAddress(s)) return false;
  return (
    /^ssh(\s+|:\/\/)/i.test(s) ||
    s.includes('@') ||
    s.includes(':') ||
    s.includes('.') ||
    /^localhost$/i.test(s)
  );
}

export function formatQuickAddressLabel(parsed: ParsedQuickAddress): string {
  const hostPart = parsed.host.includes(':') ? `[${parsed.host}]` : parsed.host;
  const userPrefix = parsed.explicitUser ? `${parsed.user}@` : '';
  const portSuffix = parsed.port !== 22 ? `:${parsed.port}` : '';
  return `${userPrefix}${hostPart}${portSuffix}`;
}
