import { invokeTauri } from './tauriBridge';

export function safeExternalHref(href: string): string | null {
  const trimmed = href.trim();
  if (!/^(https?:\/\/|mailto:)/i.test(trimmed) || /[\u0000-\u0020\u007f]/.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (!['https:', 'http:', 'mailto:'].includes(parsed.protocol) || parsed.username || parsed.password) {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

export async function openExternalUrl(href: string): Promise<void> {
  const safe = safeExternalHref(href);
  if (!safe) return;
  const result = invokeTauri('open_external_url', { url: safe });
  if (result) {
    await result;
    return;
  }
  window.open(safe, '_blank', 'noopener,noreferrer');
}

export function interceptAnchorClick(event: MouseEvent, onError?: (err: unknown) => void): void {
  if (event.type === 'auxclick' && event.button !== 1) return;
  const target = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[href]') : null;
  if (!target) return;
  const href = target.getAttribute('href');
  if (!href) return;
  event.preventDefault();
  event.stopPropagation();
  void openExternalUrl(href).catch((err) => onError?.(err));
}

export function externalLinks(node: HTMLElement, onError?: (err: unknown) => void) {
  let handlerError = onError;
  const handle = (event: MouseEvent) => interceptAnchorClick(event, handlerError);
  node.addEventListener('click', handle);
  node.addEventListener('auxclick', handle);
  return {
    update(next?: (err: unknown) => void) {
      handlerError = next;
    },
    destroy() {
      node.removeEventListener('click', handle);
      node.removeEventListener('auxclick', handle);
    },
  };
}
