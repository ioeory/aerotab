<script lang="ts">
  import { tick } from 'svelte';
  import { AlertTriangle } from '@lucide/svelte';
  import { confirmUi } from '../lib/confirm.svelte';
  import { i18n } from '../lib/i18n.svelte';
  import { portal } from '../lib/portal';

  let dialog = $state<HTMLDialogElement | null>(null);
  let promptInput = $state<HTMLInputElement | null>(null);
  let promptTextarea = $state<HTMLTextAreaElement | null>(null);
  let cancelButton = $state<HTMLButtonElement | null>(null);
  let confirmButton = $state<HTMLButtonElement | null>(null);

  const pending = $derived(confirmUi.pending);
  const isPrompt = $derived(pending?.kind === 'prompt');
  const isDanger = $derived(pending?.kind === 'confirm' && !!pending.danger);

  function positionDialog() {
    if (!dialog || !pending?.position) return;
    const pad = 8;
    const w = dialog.offsetWidth;
    const h = dialog.offsetHeight;
    let x = pending.position.x;
    let y = pending.position.y;
    if (x + w + pad > window.innerWidth) x = Math.max(pad, window.innerWidth - w - pad);
    if (y + h + pad > window.innerHeight) y = Math.max(pad, window.innerHeight - h - pad);
    x = Math.max(pad, x);
    y = Math.max(pad, y);
    dialog.style.left = `${x}px`;
    dialog.style.top = `${y}px`;
  }

  $effect(() => {
    if (!pending) {
      dialog?.close();
      return;
    }
    if (pending.kind === 'prompt') {
      confirmUi.promptValue = pending.defaultValue;
    }
    void tick().then(() => {
      if (dialog && !dialog.open) dialog.showModal();
      if (pending?.position) positionDialog();
      if (pending.kind === 'prompt') {
        if (pending.multiline) {
          promptTextarea?.focus();
          promptTextarea?.select();
        } else {
          promptInput?.focus();
          promptInput?.select();
        }
      } else if (pending.danger) {
        // Safe default focus on Cancel for destructive confirmations (modern-web-guidance: dialog)
        cancelButton?.focus();
      } else {
        confirmButton?.focus();
      }
    });
  });

  function confirmLabel(): string {
    const custom = pending?.confirmLabel?.trim();
    if (custom) return custom;
    return i18n.t('common.ok');
  }

  function cancelLabel(): string {
    const custom = pending?.cancelLabel?.trim();
    if (custom) return custom;
    return i18n.t('common.cancel');
  }

  function dialogStyle(): string {
    const pos = pending?.position;
    if (!pos) return '';
    return 'margin: 0;';
  }

  function onConfirm(ev?: MouseEvent) {
    ev?.stopPropagation();
    ev?.preventDefault();
    if (!pending) return;
    if (pending.kind === 'confirm') confirmUi.finishConfirm(true);
    else confirmUi.finishPrompt(confirmUi.promptValue.trim() || null);
  }

  function onCancel(ev?: MouseEvent) {
    ev?.stopPropagation();
    ev?.preventDefault();
    confirmUi.cancel();
  }

  function onDialogClose() {
    if (!confirmUi.wasSettled() && confirmUi.pending) {
      confirmUi.cancel();
    }
    if (dialog) dialog.returnValue = '';
    confirmUi.resetSettled();
  }

  function dialogLabelledBy(): string {
    return pending?.title ? 'app-confirm-title' : 'app-confirm-message';
  }

  function dialogDescribedBy(): string | undefined {
    return pending?.title ? 'app-confirm-message' : undefined;
  }
</script>

{#if pending}
  <div use:portal class="contents">
    <dialog
      bind:this={dialog}
      class="app-confirm-dialog {pending?.position ? 'app-confirm-dialog--anchored' : ''} w-[min(460px,calc(100vw-32px))] min-w-0 max-h-[calc(100dvh-32px)] overflow-y-auto"
      style={dialogStyle()}
      onclose={onDialogClose}
      aria-labelledby={dialogLabelledBy()}
      aria-describedby={dialogDescribedBy()}
    >
      <div class="confirm-body">
        {#if pending.title}
          <div class="confirm-title-row">
            {#if isDanger}
              <span class="confirm-danger-icon" aria-hidden="true">
                <AlertTriangle size={16} />
              </span>
            {/if}
            <h1 id="app-confirm-title" class="confirm-title">{pending.title}</h1>
          </div>
        {/if}

        <div class="confirm-msg-row">
          {#if isDanger && !pending.title}
            <span class="confirm-danger-icon" aria-hidden="true">
              <AlertTriangle size={16} />
            </span>
          {/if}
          <p id="app-confirm-message" class="confirm-message">{pending.message}</p>
        </div>

        {#if isPrompt && pending.kind === 'prompt'}
          {#if pending.multiline}
            <textarea
              bind:this={promptTextarea}
              bind:value={confirmUi.promptValue}
              class="input w-full mt-3 resize-y min-h-[76px]"
              rows={pending.rows}
              placeholder={pending.placeholder ?? ''}
              aria-labelledby="app-confirm-message"
              onkeydown={(e) => {
                if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
                  e.preventDefault();
                  onConfirm();
                }
              }}
            ></textarea>
          {:else}
            <input
              bind:this={promptInput}
              bind:value={confirmUi.promptValue}
              type="text"
              class="input w-full mt-3"
              placeholder={pending.placeholder ?? ''}
              aria-labelledby="app-confirm-message"
              onkeydown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  onConfirm();
                }
              }}
            />
          {/if}
        {/if}
      </div>

      <footer class="confirm-footer">
        <button bind:this={cancelButton} type="button" class="btn-secondary" onclick={onCancel}>
          {cancelLabel()}
        </button>
        <button
          bind:this={confirmButton}
          type="button"
          class={isDanger ? 'btn-danger' : 'btn-primary'}
          onclick={onConfirm}
        >
          {confirmLabel()}
        </button>
      </footer>
    </dialog>
  </div>
{/if}

<style>
  .confirm-body {
    padding: 18px 20px 16px;
  }

  .confirm-title-row,
  .confirm-msg-row {
    display: flex;
    align-items: flex-start;
    gap: 10px;
  }

  .confirm-title-row {
    align-items: center;
    margin-bottom: 8px;
  }

  .confirm-danger-icon {
    display: inline-grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: var(--radius-sm);
    background: var(--color-danger-soft);
    color: var(--color-danger);
    border: 1px solid color-mix(in oklab, var(--color-danger) 40%, var(--color-border-soft));
    flex-shrink: 0;
  }

  .confirm-title {
    margin: 0;
    font-size: var(--text-section);
    line-height: 1.3;
    font-weight: 600;
    color: var(--color-fg);
  }

  .confirm-message {
    margin: 0;
    font-size: var(--text-ui);
    line-height: var(--leading-help);
    color: var(--color-fg);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
    flex: 1;
    min-width: 0;
  }

  .confirm-footer {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 20px;
    background: var(--color-bg-soft);
    border-top: 1px solid var(--color-border-soft);
  }
</style>
