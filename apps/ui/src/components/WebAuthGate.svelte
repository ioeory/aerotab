<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { AlertTriangle, Eye, EyeOff, Lock, ShieldAlert, ShieldCheck } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';
  import {
    loginWeb,
    WebAuthError,
    type WebCapabilities,
    DEFAULT_WEB_CAPABILITIES,
  } from '../lib/webCapabilities';
  import logoUrl from '../assets/logo.png';

  interface Props {
    onAuthenticated: (caps: WebCapabilities) => void;
  }

  let { onAuthenticated }: Props = $props();
  let password = $state('');
  let showPassword = $state(false);
  let capsLockOn = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let passwordEl = $state<HTMLInputElement | null>(null);

  const originInfo = $derived.by(() => {
    if (typeof window === 'undefined') {
      return { host: 'localhost', mode: 'local' as const };
    }
    const { protocol, host, hostname } = window.location;
    const isHttps = protocol === 'https:';
    const isLoopback = hostname === 'localhost' || hostname === '127.0.0.1' || hostname === '[::1]';
    const mode = isHttps ? ('https' as const) : isLoopback ? ('local' as const) : ('http' as const);
    return { host: host || hostname || 'localhost', mode };
  });

  const describedBy = $derived.by(() => {
    const ids: string[] = [];
    if (error) ids.push('web-auth-error');
    if (capsLockOn) ids.push('web-auth-capslock');
    return ids.length ? ids.join(' ') : undefined;
  });

  onMount(() => {
    passwordEl?.focus();
  });

  function updateCapsLock(ev: KeyboardEvent) {
    if (typeof ev.getModifierState === 'function') {
      capsLockOn = ev.getModifierState('CapsLock');
    }
  }

  function resolveAuthError(err: unknown): string {
    if (err instanceof WebAuthError) {
      if (err.code === 'rate_limited') return i18n.t('web.auth.rateLimited');
      if (err.code === 'invalid_password') return i18n.t('web.auth.invalidPassword');
      return i18n.t('web.auth.failed');
    }
    if (err instanceof TypeError) {
      return i18n.t('web.auth.networkError');
    }
    return err instanceof Error && err.message ? err.message : i18n.t('web.auth.failed');
  }

  async function focusPasswordInput(selectText = false) {
    await tick();
    passwordEl?.focus();
    if (selectText) passwordEl?.select();
  }

  async function onSubmit(ev: SubmitEvent) {
    ev.preventDefault();
    if (busy) return;
    if (!password) {
      error = i18n.t('web.auth.emptyPassword');
      await focusPasswordInput(false);
      return;
    }
    busy = true;
    error = null;
    try {
      const status = await loginWeb(password);
      password = '';
      if (!status.authenticated) {
        error = i18n.t('web.auth.failed');
        await focusPasswordInput(true);
        return;
      }
      onAuthenticated(status.capabilities ?? DEFAULT_WEB_CAPABILITIES);
    } catch (e) {
      error = resolveAuthError(e);
      await focusPasswordInput(true);
    } finally {
      busy = false;
    }
  }
</script>

<main
  class="settings-overlay-root fixed inset-0 z-[120] h-full overflow-y-auto bg-[var(--color-bg)] px-4 pt-10 pb-8 sm:flex sm:items-center sm:justify-center sm:py-6"
>
  <form
    method="post"
    action="/api/auth/login"
    novalidate
    aria-labelledby="web-auth-title"
    class="mx-auto w-full max-w-md rounded-xl border border-[var(--color-border)] bg-[var(--color-panel)] p-6 shadow-[var(--shadow-lg)] space-y-5"
    onsubmit={onSubmit}
  >
    <div class="flex items-start gap-3.5">
      <img src={logoUrl} alt="" width="36" height="36" class="h-9 w-9 shrink-0 rounded-lg border border-[var(--color-border-soft)] bg-[var(--color-bg-soft)] p-0.5" />
      <div class="min-w-0 flex-1 space-y-1">
        <h1 id="web-auth-title" class="text-lg font-semibold leading-snug text-[var(--color-fg)]">
          {i18n.t('web.auth.title')}
        </h1>
        <p class="text-sm leading-relaxed text-[var(--color-fg-muted)]">
          {i18n.t('web.auth.subtitle')}
        </p>
      </div>
    </div>

    <div
      class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--color-border-soft)] bg-[var(--color-bg-soft)] px-3 py-2 text-xs"
    >
      <span class="font-mono text-[var(--color-fg)] truncate max-w-[220px]" title={originInfo.host}>
        {originInfo.host}
      </span>
      {#if originInfo.mode === 'https'}
        <span class="inline-flex items-center gap-1.5 text-[var(--color-success)]">
          <ShieldCheck size={14} aria-hidden="true" />
          <span>{i18n.t('web.auth.tlsSecure')}</span>
        </span>
      {:else if originInfo.mode === 'local'}
        <span class="inline-flex items-center gap-1.5 text-[var(--color-info)]">
          <Lock size={14} aria-hidden="true" />
          <span>{i18n.t('web.auth.tlsLocal')}</span>
        </span>
      {:else}
        <span class="inline-flex items-center gap-1.5 text-[var(--color-warning)]">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{i18n.t('web.auth.tlsInsecure')}</span>
        </span>
      {/if}
    </div>

    {#if error}
      <div
        id="web-auth-error"
        role="alert"
        class="flex items-start gap-2.5 rounded-lg border border-[var(--color-danger)]/50 bg-[var(--color-danger-soft)] px-3.5 py-2.5 text-sm text-[var(--color-danger)]"
      >
        <ShieldAlert size={16} class="mt-0.5 shrink-0" aria-hidden="true" />
        <span>{error}</span>
      </div>
    {/if}

    <div class="space-y-2">
      <label for="web-auth-password" class="block text-sm font-medium text-[var(--color-fg)]">
        {i18n.t('web.auth.passwordLabel')}
      </label>
      <div class="relative flex items-center">
        <input
          bind:this={passwordEl}
          id="web-auth-password"
          name="password"
          type={showPassword ? 'text' : 'password'}
          bind:value={password}
          autocomplete="current-password"
          enterkeyhint="done"
          required
          disabled={busy}
          aria-invalid={error ? 'true' : undefined}
          aria-describedby={describedBy}
          oninput={() => { if (error) error = null; }}
          onkeydown={updateCapsLock}
          onkeyup={updateCapsLock}
          class="min-h-[48px] w-full rounded-lg border border-[var(--color-border)] bg-[var(--color-bg-soft)] pl-3.5 pr-12 text-base sm:text-sm text-[var(--color-fg)] placeholder:text-[var(--color-fg-muted)] transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--color-focus-ring)] focus-visible:border-[var(--color-accent)] disabled:opacity-60"
          placeholder={i18n.t('web.auth.passwordPlaceholder')}
        />
        <button
          type="button"
          class="absolute right-1 inline-flex min-h-[44px] min-w-[44px] items-center justify-center rounded-md text-[var(--color-fg-muted)] transition-colors hover:bg-[var(--color-panel-2)] hover:text-[var(--color-fg)] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--color-focus-ring)]"
          aria-pressed={showPassword}
          aria-label={i18n.t(showPassword ? 'web.auth.hidePassword' : 'web.auth.showPassword')}
          aria-describedby="web-auth-toggle-warning"
          onclick={() => {
            showPassword = !showPassword;
            passwordEl?.focus();
          }}
        >
          {#if showPassword}
            <EyeOff size={18} aria-hidden="true" />
          {:else}
            <Eye size={18} aria-hidden="true" />
          {/if}
        </button>
        <span id="web-auth-toggle-warning" class="visually-hidden">
          {i18n.t('web.auth.showPasswordWarning')}
        </span>
      </div>
      {#if capsLockOn}
        <p id="web-auth-capslock" class="flex items-center gap-1.5 text-xs text-[var(--color-warning)]">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>{i18n.t('web.auth.capsLockOn')}</span>
        </p>
      {/if}
    </div>

    <button
      type="submit"
      disabled={busy}
      class="min-h-[48px] w-full rounded-lg bg-[var(--color-accent)] px-4 py-2.5 text-base sm:text-sm font-semibold text-[var(--color-accent-fg)] transition hover:opacity-95 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--color-focus-ring)] disabled:cursor-not-allowed disabled:opacity-60"
    >
      {busy ? i18n.t('web.auth.submitting') : i18n.t('web.auth.submit')}
    </button>

    <p class="flex items-center justify-center gap-1.5 text-xs text-[var(--color-fg-muted)]">
      <Lock size={12} aria-hidden="true" />
      <span>{i18n.t('web.auth.cookieHint')}</span>
    </p>
  </form>
</main>
