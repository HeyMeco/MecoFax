<script lang="ts">
  import type { SipAccount, SipPreset, T38Mode } from '../api/types';
  import Field from '../ui/Field.svelte';
  import Switch from '../ui/Switch.svelte';
  import Segmented from '../ui/Segmented.svelte';
  import FritzGuide from './FritzGuide.svelte';
  import { applyPreset, detectPreset } from './newAccount';
  import { untrack } from 'svelte';
  import { i18n, t } from '../i18n/index.svelte';
  import { Eye, EyeOff, ChevronDown, Router, Globe, Server, Info } from '@lucide/svelte';

  interface Props {
    account: SipAccount;
    presets: SipPreset[];
    errors?: Record<string, string>;
    showAdvanced?: boolean;
  }
  let { account = $bindable(), presets, errors = {}, showAdvanced = false }: Props = $props();

  const isNew = untrack(() => !account.id);
  let presetId = $state(untrack(() => detectPreset(account, presets)) || (isNew ? '' : 'generic'));
  let showPw = $state(false);
  let guideOpen = $state(isNew);
  let advOpen = $state(false);
  const uid = Math.random().toString(36).slice(2, 7);
  const ro = $derived(account.managed);

  $effect(() => {
    // Presets may arrive after mount.
    if (!presetId && presets.length && account.registrar) presetId = detectPreset(account, presets);
  });

  const preset = $derived(presets.find((p) => p.id === presetId));
  const hint = $derived(preset ? (i18n.lang === 'de' ? preset.hint_de : preset.hint_en) : undefined);

  function choose(p: SipPreset) {
    if (ro) return;
    presetId = p.id;
    applyPreset(account, p);
    if (p.id === 'fritzbox') guideOpen = true;
  }

  function presetIcon(id: string) {
    return id === 'fritzbox' ? Router : id === 'generic' ? Server : Globe;
  }

  function toggleCodec(c: 'pcma' | 'pcmu', on: boolean) {
    const s = new Set(account.codecs);
    if (on) s.add(c);
    else s.delete(c);
    account.codecs = (['pcma', 'pcmu'] as const).filter((x) => s.has(x));
  }

  const t38Desc = $derived(
    account.t38 === 'off' ? t('set.sip.t38OffDesc') : account.t38 === 'accept' ? t('set.sip.t38AcceptDesc') : t('set.sip.t38InitiateDesc'),
  );

  // Nullable text helpers
  function nv(v: string): string | null {
    return v.trim() ? v.trim() : null;
  }
</script>

<div class="saf">
  {#if presets.length && !ro}
    <div>
      <div class="label" id="pp-{uid}">{t('set.sip.provider')}</div>
      <div class="presets" role="radiogroup" aria-labelledby="pp-{uid}">
        {#each presets as p (p.id)}
          {@const Icon = presetIcon(p.id)}
          <button type="button" class="preset" role="radio" aria-checked={presetId === p.id} onclick={() => choose(p)}>
            <Icon size={18} />
            <span>{p.id === 'generic' ? t('set.sip.generic') : p.name}</span>
          </button>
        {/each}
      </div>
      {#if hint}
        <div class="hint small"><Info size={14} /> <span>{hint}</span></div>
      {/if}
    </div>
  {/if}

  {#if presetId === 'fritzbox'}
    <div class="guide">
      <button type="button" class="guide-toggle" aria-expanded={guideOpen} onclick={() => (guideOpen = !guideOpen)}>
        <ChevronDown size={16} class={guideOpen ? 'rot' : ''} />
        {t('set.fritz.howTo')}
      </button>
      {#if guideOpen}
        <div class="guide-body"><FritzGuide /></div>
      {/if}
    </div>
  {/if}

  <div class="grid-2">
    <Field label={t('set.sip.name')} for="sn-{uid}" help={t('set.sip.nameHelp')} error={errors.name}>
      <input id="sn-{uid}" class="input" bind:value={account.name} disabled={ro} placeholder="FRITZ!Box" />
    </Field>
    <Field label={t('set.sip.registrar')} for="sr-{uid}" help={t('set.sip.registrarHelp')} error={errors.registrar}>
      <input id="sr-{uid}" class="input mono" bind:value={account.registrar} disabled={ro} placeholder="fritz.box" autocomplete="off" spellcheck="false" />
    </Field>
    <Field label={t('set.sip.username')} for="su-{uid}" help={presetId === 'fritzbox' ? t('set.sip.usernameFritzHelp') : t('set.sip.usernameHelp')} error={errors.username}>
      <input id="su-{uid}" class="input mono" bind:value={account.username} disabled={ro} autocomplete="off" spellcheck="false" />
    </Field>
    <Field label={t('set.sip.password')} for="spw-{uid}" error={errors.password} help={account.password_set ? t('set.sip.passwordKeep') : undefined}>
      <div class="pw">
        <input
          id="spw-{uid}"
          class="input"
          type={showPw ? 'text' : 'password'}
          value={account.password ?? ''}
          oninput={(e) => (account.password = (e.currentTarget as HTMLInputElement).value)}
          disabled={ro}
          autocomplete="new-password"
          placeholder={account.password_set ? t('set.unchanged') : ''}
        />
        <button type="button" class="btn ghost icon sm eye" aria-label={showPw ? t('set.hidePassword') : t('set.showPassword')} onclick={() => (showPw = !showPw)}>
          {#if showPw}<EyeOff size={16} />{:else}<Eye size={16} />{/if}
        </button>
      </div>
    </Field>
  </div>

  {#if showAdvanced}
    <div class="adv">
      <button type="button" class="guide-toggle" aria-expanded={advOpen} onclick={() => (advOpen = !advOpen)}>
        <ChevronDown size={16} class={advOpen ? 'rot' : ''} />
        {t('set.sip.advanced')}
      </button>
      {#if advOpen}
        <div class="adv-body stack">
          <div class="grid-2">
            <Field label={t('set.sip.outboundProxy')} for="sop-{uid}" optional help={t('set.sip.outboundProxyHelp')}>
              <input id="sop-{uid}" class="input mono" value={account.outbound_proxy ?? ''} oninput={(e) => (account.outbound_proxy = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
            </Field>
            <Field label={t('set.sip.transport')}>
              <Segmented
                bind:value={account.transport}
                label={t('set.sip.transport')}
                disabled={ro}
                options={[
                  { value: 'udp' as const, label: 'UDP' },
                  { value: 'tcp' as const, label: 'TCP' },
                ]}
              />
            </Field>
            <Field label={t('set.sip.authUser')} for="sau-{uid}" optional help={t('set.sip.authUserHelp')}>
              <input id="sau-{uid}" class="input mono" value={account.auth_username ?? ''} oninput={(e) => (account.auth_username = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
            </Field>
            <Field label={t('set.sip.domain')} for="sd-{uid}" optional help={t('set.sip.domainHelp')}>
              <input id="sd-{uid}" class="input mono" value={account.domain ?? ''} oninput={(e) => (account.domain = nv((e.currentTarget as HTMLInputElement).value))} disabled={ro} />
            </Field>
            <Field label={t('set.sip.expires')} for="se-{uid}" help={t('set.sip.expiresHelp')}>
              <input id="se-{uid}" type="number" min="60" max="3600" class="input" bind:value={account.register_expires} disabled={ro || !account.register} />
            </Field>
            <div class="codecs">
              <div class="label">{t('set.sip.codecs')}</div>
              <label class="check"><input type="checkbox" checked={account.codecs.includes('pcma')} disabled={ro} onchange={(e) => toggleCodec('pcma', (e.currentTarget as HTMLInputElement).checked)} /> G.711 A-law (PCMA)</label>
              <label class="check"><input type="checkbox" checked={account.codecs.includes('pcmu')} disabled={ro} onchange={(e) => toggleCodec('pcmu', (e.currentTarget as HTMLInputElement).checked)} /> G.711 µ-law (PCMU)</label>
              {#if account.codecs.length === 0}<div class="error-text">{t('set.sip.codecRequired')}</div>{/if}
            </div>
          </div>
          <Switch bind:checked={account.register} label={t('set.sip.register')} description={t('set.sip.registerDesc')} disabled={ro} />
          <Field label={t('set.sip.t38')}>
            <Segmented
              bind:value={account.t38}
              label={t('set.sip.t38')}
              disabled={ro}
              options={[
                { value: 'off' as T38Mode, label: t('set.sip.t38Off') },
                { value: 'accept' as T38Mode, label: t('set.sip.t38Accept') },
                { value: 'initiate' as T38Mode, label: t('set.sip.t38Initiate') },
              ]}
            />
            <div class="help">{t38Desc}</div>
          </Field>
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .saf {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
  }
  .presets {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 1fr));
    gap: var(--sp-2);
  }
  .preset {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border: 1.5px solid var(--border);
    border-radius: var(--r-md);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-md);
    font-weight: 560;
    cursor: pointer;
    text-align: left;
    min-height: 46px;
  }
  .preset :global(svg) {
    color: var(--text-3);
    flex-shrink: 0;
  }
  .preset:hover {
    border-color: var(--border-strong);
  }
  .preset[aria-checked='true'] {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 55%, var(--bg-elev));
  }
  .preset[aria-checked='true'] :global(svg) {
    color: var(--accent);
  }
  .hint {
    display: flex;
    gap: 6px;
    align-items: flex-start;
    margin-top: var(--sp-2);
    color: var(--text-2);
  }
  .hint :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
    color: var(--info);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .guide,
  .adv {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--surface-2);
  }
  .guide-toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: var(--sp-3) var(--sp-4);
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    font-weight: 600;
    font-size: var(--fs-md);
    cursor: pointer;
    text-align: left;
    border-radius: var(--r-lg);
  }
  .guide-toggle :global(svg) {
    transition: transform var(--dur) var(--ease);
    transform: rotate(-90deg);
    color: var(--text-3);
  }
  .guide-toggle :global(svg.rot) {
    transform: none;
  }
  .guide-body,
  .adv-body {
    padding: 0 var(--sp-4) var(--sp-4);
  }
  .pw {
    position: relative;
  }
  .pw .input {
    padding-right: 40px;
  }
  .eye {
    position: absolute;
    right: 4px;
    top: 4px;
  }
  .codecs {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-md);
    cursor: pointer;
  }
</style>
