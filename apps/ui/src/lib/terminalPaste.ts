export interface PastePolicy {
  trim: boolean;
  flatten: boolean;
  warn: boolean;
  confirm: (count: number) => Promise<boolean>;
}

/**
 * Normalize line endings and apply trim/flatten/multiline-confirm policy
 * before writing clipboard text to a terminal session.
 */
export async function preparePasteText(raw: string, policy: PastePolicy): Promise<string | null> {
  // Normalize CR/CRLF first so multiline warn/flatten see one newline per line,
  // and so paste paths cannot forward Windows CRLF as double submits.
  let text = raw.replace(/\r\n|\r/g, '\n');
  if (policy.trim) text = text.replace(/[ \t]+$/gm, '');
  if (policy.flatten) text = text.replace(/\r?\n/g, ' ');
  if (policy.warn && text.includes('\n') && text.length > 200) {
    const approved = await policy.confirm(text.length);
    if (!approved) return null;
  }
  return text;
}
