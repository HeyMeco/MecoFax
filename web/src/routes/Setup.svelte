<script lang="ts">
  import { onDestroy } from 'svelte';
  import { api } from '../lib/api/client';
  import type { AccountStatus, Lang, SipAccount, SipPreset, User } from '../lib/api/types';
  import { app, loadAuth, loadSettings, loadNumbers, patchSettings } from '../lib/stores/app.svelte';
  import { live } from '../lib/stores/live.svelte';
  import { t, i18n, setLang } from '../lib/i18n/index.svelte';
  import { errorText, fieldErrors } from '../lib/domain';
  import { stationIdProblem, suggestStationId, numberProblem, normalizeNumber } from '../lib/util/phone';
  import { navigate } from '../lib/router.svelte';
  import Logo from '../lib/ui/Logo.svelte';
  import HeaderPreview from '../lib/ui/HeaderPreview.svelte';
  import SipAccountFields from '../lib/sip/SipAccountFields.svelte';
  import RegStatus from '../lib/sip/RegStatus.svelte';
  import { newAccount, newNumber } from '../lib/sip/newAccount';
  import { Check, ArrowRight, ArrowLeft, Eye, EyeOff, Lock, Wifi, PenLine, Inbox, LoaderCircle, Languages, UserRound, Building2, Phone, PartyPopper } from '@lucide/svelte';

  type Step = 'lang' | 'account' | 'station' | 'sip' | 'done';
  const STEPS: Step[] = ['lang', 'account', 'station', 'sip', 'done'];
  let step = $state<Step>('lang');
  const idx = $derived(STEPS.indexOf(step));
  let busy = $state(false);
  let error = $state<string | null>(null);
  let done = $state<Record<string, boolean>>({});

  // account
  let username = $state('admin');
  let password = $state('');
  let password2 = $state('');
  let showPw = $state(false);
  let requireLogin = $state(false);
  let accErrors = $state<Record<string, string>>({});

  // station
  let stationName = $state('');
  let company = $state('');
  let faxNumber = $state('');
  let stationId = $state('');
  let stationIdTouched = $state(false);
  const stationProblem = $derived(stationIdProblem(stationId));

  // sip
  let presets = $state<SipPreset[]>([]);
  let account = $state<SipAccount>(newAccount());
  let savedAccountId = $state<string | null>(null);
  let sipErrors = $state<Record<string, string>>({});
  let poll: ReturnType<typeof setInterval> | null = null;

  $effect(() => {
    if (!stationIdTouched) stationId = faxNumber ? suggestStationId(faxNumber) : '';
  });

  function chooseLang(l: Lang) {
    setLang(l);
  }

  async function submitAccount() {
    accErrors = {};
    if (!username.trim()) accErrors.username = t('field.required');
    if (requireLogin && password.length < 6) accErrors.password = t('setup.pwTooShort');
    if (password && password !== password2) accErrors.password2 = t('setup.pwMismatch');
    if (Object.keys(accErrors).length) return;
    busy = true;
    error = null;
    try {
      await api.post<User>('/auth/setup', {
        username: username.trim(),
        password: password || undefined,
        require_login: requireLogin,
        language: i18n.lang,
      });
      done.account = true;
      await loadSettings().catch(() => {});
      stationName = app.settings?.general.station_name ?? '';
      if (stationName === 'MecoFax') stationName = '';
      company = app.settings?.general.company ?? '';
      step = 'station';
    } catch (e) {
      const fe = fieldErrors(e);
      if (Object.keys(fe).length) accErrors = fe;
      else error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function submitStation() {
    if (stationProblem) return;
    busy = true;
    error = null;
    try {
      await patchSettings({
        general: {
          station_name: stationName.trim() || 'MecoFax',
          station_id: stationId.trim(),
          company: company.trim(),
          language: i18n.lang,
        },
      });
      done.station = true;
      await goSip();
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function goSip() {
    step = 'sip';
    if (!presets.length) {
      try {
        const r = await api.get<SipPreset[] | { items: SipPreset[] }>('/sip/presets');
        presets = Array.isArray(r) ? r : r.items;
      } catch {
        presets = [];
      }
    }
    if (!account.numbers.length) {
      const n = newNumber(true);
      n.number = faxNumber ? normalizeNumber(faxNumber) : '';
      n.label = t('setup.defaultLabel');
      account.numbers = [n];
    }
  }

  async function submitSip() {
    sipErrors = {};
    if (!account.registrar.trim()) sipErrors.registrar = t('field.required');
    if (!account.username.trim()) sipErrors.username = t('field.required');
    if (account.numbers[0] && account.numbers[0].number && numberProblem(account.numbers[0].number)) sipErrors.number = t('field.invalid_number');
    if (Object.keys(sipErrors).length) return;
    busy = true;
    error = null;
    try {
      const body = { ...account, numbers: account.numbers.filter((n) => n.number.trim()) };
      const saved = savedAccountId
        ? await api.put<SipAccount>(`/sip/accounts/${savedAccountId}`, { ...body, id: savedAccountId })
        : await api.post<SipAccount>('/sip/accounts', body);
      savedAccountId = saved.id;
      account = { ...saved, password: '' };
      done.sip = true;
      startPolling();
    } catch (e) {
      const fe = fieldErrors(e);
      if (Object.keys(fe).length) sipErrors = fe;
      else error = errorText(e);
    } finally {
      busy = false;
    }
  }

  function startPolling() {
    if (poll) return;
    const tick = async () => {
      try {
        live.registrations = await api.get<AccountStatus[]>('/sip/status');
      } catch {
        /* ignore */
      }
    };
    void tick();
    poll = setInterval(tick, 1500);
  }
  onDestroy(() => poll && clearInterval(poll));

  const regState = $derived(savedAccountId ? live.registrations.find((r) => r.account_id === savedAccountId)?.registration.state : undefined);

  async function finish(to: string) {
    if (poll) clearInterval(poll);
    await loadNumbers();
    await loadAuth();
    navigate(to, { replace: true, force: true });
  }

  const stepMeta = $derived([
    { s: 'lang' as Step, label: t('setup.step.lang'), icon: Languages },
    { s: 'account' as Step, label: t('setup.step.account'), icon: UserRound },
    { s: 'station' as Step, label: t('setup.step.station'), icon: Building2 },
    { s: 'sip' as Step, label: t('setup.step.sip'), icon: Phone },
    { s: 'done' as Step, label: t('setup.step.done'), icon: Check },
  ]);
</script>

<div class="setup">
  <header class="top">
    <Logo size={34} withText />
    <div class="lang-switch">
      <button class="btn ghost sm" aria-pressed={i18n.lang === 'de'} onclick={() => chooseLang('de')}>DE</button>
      <button class="btn ghost sm" aria-pressed={i18n.lang === 'en'} onclick={() => chooseLang('en')}>EN</button>
    </div>
  </header>

  <ol class="stepper" aria-label={t('setup.progress')}>
    {#each stepMeta as m, i (m.s)}
      {@const Icon = m.icon}
      <li class:active={i === idx} class:past={i < idx} aria-current={i === idx ? 'step' : undefined}>
        <span class="bubble">{#if i < idx}<Check size={14} />{:else}<Icon size={14} />{/if}</span>
        <span class="slabel">{m.label}</span>
      </li>
    {/each}
  </ol>

  <main class="card panel">
    {#if error}<div class="alert" role="alert">{error}</div>{/if}

    {#if step === 'lang'}
      <h1>{t('setup.welcome')}</h1>
      <p class="lead">{t('setup.welcomeText')}</p>
      <div class="langs" role="radiogroup" aria-label={t('user.language')}>
        <button role="radio" aria-checked={i18n.lang === 'de'} class="lang" onclick={() => chooseLang('de')}>
          <span class="flag">DE</span><span><strong>Deutsch</strong><span class="muted small">Benutzeroberfläche, Deckblatt und Kopfzeile auf Deutsch</span></span>
        </button>
        <button role="radio" aria-checked={i18n.lang === 'en'} class="lang" onclick={() => chooseLang('en')}>
          <span class="flag">EN</span><span><strong>English</strong><span class="muted small">User interface, cover page and header line in English</span></span>
        </button>
      </div>
      <div class="actions">
        <span></span>
        <button class="btn primary lg" onclick={() => (step = 'account')}>{t('common.next')} <ArrowRight size={18} /></button>
      </div>
    {:else if step === 'account'}
      <h1>{t('setup.accountTitle')}</h1>
      <p class="lead">{t('setup.accountText')}</p>
      <form
        class="form"
        onsubmit={(e) => {
          e.preventDefault();
          void submitAccount();
        }}
        novalidate
      >
        <div class="label">{t('setup.access')}</div>
        <div class="choice" role="radiogroup" aria-label={t('setup.access')}>
          <button type="button" role="radio" aria-checked={!requireLogin} class="opt" onclick={() => (requireLogin = false)}>
            <span class="opt-ico"><Wifi size={20} /></span>
            <span class="opt-txt">
              <strong>{t('setup.open')}</strong>
              <span>{t('setup.openText')}</span>
              <span class="tag">{t('setup.openTag')}</span>
            </span>
          </button>
          <button type="button" role="radio" aria-checked={requireLogin} class="opt" onclick={() => (requireLogin = true)}>
            <span class="opt-ico"><Lock size={20} /></span>
            <span class="opt-txt">
              <strong>{t('setup.locked')}</strong>
              <span>{t('setup.lockedText')}</span>
              <span class="tag">{t('setup.lockedTag')}</span>
            </span>
          </button>
        </div>
        <p class="help">{t('setup.accessHelp')}</p>

        <div class="grid-2">
          <div>
            <label class="label" for="su-user">{t('login.username')}</label>
            <input id="su-user" class="input" bind:value={username} autocomplete="username" autocapitalize="none" aria-invalid={!!accErrors.username} />
            {#if accErrors.username}<div class="error-text">{accErrors.username}</div>{/if}
          </div>
          <div></div>
          <div>
            <label class="label" for="su-pw">{t('login.password')} {#if !requireLogin}<span class="optl">{t('common.optional')}</span>{/if}</label>
            <div class="pw">
              <input id="su-pw" class="input" type={showPw ? 'text' : 'password'} bind:value={password} autocomplete="new-password" aria-invalid={!!accErrors.password} />
              <button type="button" class="btn ghost icon sm eye" aria-label={showPw ? t('login.hide') : t('login.show')} onclick={() => (showPw = !showPw)}>
                {#if showPw}<EyeOff size={16} />{:else}<Eye size={16} />{/if}
              </button>
            </div>
            {#if accErrors.password}<div class="error-text">{accErrors.password}</div>{:else}<div class="help">{requireLogin ? t('setup.pwHelpRequired') : t('setup.pwHelpOptional')}</div>{/if}
          </div>
          <div>
            <label class="label" for="su-pw2">{t('setup.pwRepeat')}</label>
            <input id="su-pw2" class="input" type={showPw ? 'text' : 'password'} bind:value={password2} autocomplete="new-password" disabled={!password} aria-invalid={!!accErrors.password2} />
            {#if accErrors.password2}<div class="error-text">{accErrors.password2}</div>{/if}
          </div>
        </div>
        <div class="actions">
          <button type="button" class="btn ghost" onclick={() => (step = 'lang')}><ArrowLeft size={16} /> {t('common.back')}</button>
          <button type="submit" class="btn primary lg" disabled={busy}>
            {#if busy}<LoaderCircle size={18} class="spin" />{/if}
            {t('setup.createAccount')} <ArrowRight size={18} />
          </button>
        </div>
      </form>
    {:else if step === 'station'}
      <h1>{t('setup.stationTitle')}</h1>
      <p class="lead">{t('setup.stationText')}</p>
      <form
        class="form"
        onsubmit={(e) => {
          e.preventDefault();
          void submitStation();
        }}
        novalidate
      >
        <div class="grid-2">
          <div>
            <label class="label" for="su-name">{t('setup.stationName')}</label>
            <input id="su-name" class="input" bind:value={stationName} placeholder={t('setup.stationNamePh')} maxlength="40" />
            <div class="help">{t('setup.stationNameHelp')}</div>
          </div>
          <div>
            <label class="label" for="su-company">{t('common.company')} <span class="optl">{t('common.optional')}</span></label>
            <input id="su-company" class="input" bind:value={company} placeholder={t('setup.companyPh')} />
          </div>
          <div>
            <label class="label" for="su-fax">{t('setup.faxNumber')}</label>
            <input id="su-fax" class="input mono" bind:value={faxNumber} inputmode="tel" placeholder="030 5557788" />
            <div class="help">{t('setup.faxNumberHelp')}</div>
          </div>
          <div>
            <label class="label" for="su-sid">{t('setup.stationId')} <span class="optl tabular">{stationId.length}/20</span></label>
            <input
              id="su-sid"
              class="input mono"
              bind:value={stationId}
              oninput={() => (stationIdTouched = true)}
              placeholder="+49 30 5557788"
              aria-invalid={!!stationProblem}
              maxlength="20"
            />
            {#if stationProblem}<div class="error-text">{t(`setup.sid.${stationProblem}`)}</div>{:else}<div class="help">{t('setup.stationIdHelp')}</div>{/if}
          </div>
        </div>
        <div>
          <div class="label">{t('setup.headerPreview')}</div>
          <HeaderPreview stationName={stationName || 'MecoFax'} {stationId} subject={t('setup.sampleSubject')} lang={i18n.lang} />
          <div class="help">{t('setup.headerPreviewHelp')}</div>
        </div>
        <div class="actions">
          <button type="button" class="btn ghost" onclick={() => goSip()}>{t('common.skip')}</button>
          <button type="submit" class="btn primary lg" disabled={busy || !!stationProblem}>
            {#if busy}<LoaderCircle size={18} class="spin" />{/if}
            {t('common.next')} <ArrowRight size={18} />
          </button>
        </div>
      </form>
    {:else if step === 'sip'}
      <h1>{t('setup.sipTitle')}</h1>
      <p class="lead">{t('setup.sipText')}</p>
      {#if presets.length}
        <form
          class="form"
          onsubmit={(e) => {
            e.preventDefault();
            void submitSip();
          }}
          novalidate
        >
          <SipAccountFields bind:account {presets} errors={sipErrors} />
          {#if account.numbers[0]}
            <div class="grid-2">
              <div>
                <label class="label" for="su-num">{t('setup.lineNumber')}</label>
                <input id="su-num" class="input mono" bind:value={account.numbers[0].number} inputmode="tel" placeholder="4930 5557788" aria-invalid={!!sipErrors.number} />
                {#if sipErrors.number}<div class="error-text">{sipErrors.number}</div>{:else}<div class="help">{t('setup.lineNumberHelp')}</div>{/if}
              </div>
              <div>
                <label class="label" for="su-numlabel">{t('common.label')}</label>
                <input id="su-numlabel" class="input" bind:value={account.numbers[0].label} />
              </div>
            </div>
          {/if}
          {#if savedAccountId}
            <div class="reg-box" class:ok={regState === 'registered'} class:bad={regState === 'failed'}>
              <RegStatus accountId={savedAccountId} />
              {#if regState === 'registered'}<p class="small">{t('setup.regOk')}</p>{:else if regState === 'failed'}<p class="small">{t('setup.regFailed')}</p>{:else}<p class="small muted">{t('setup.regWaiting')}</p>{/if}
            </div>
          {/if}
          <div class="actions">
            <button type="button" class="btn ghost" onclick={() => (step = 'done')}>{savedAccountId ? '' : t('setup.later')}{savedAccountId ? t('common.skip') : ''}</button>
            {#if savedAccountId && regState === 'registered'}
              <button type="button" class="btn primary lg" onclick={() => (step = 'done')}>{t('common.next')} <ArrowRight size={18} /></button>
            {:else}
              <button type="submit" class="btn primary lg" disabled={busy}>
                {#if busy}<LoaderCircle size={18} class="spin" />{/if}
                {savedAccountId ? t('setup.saveRetry') : t('setup.connect')}
              </button>
            {/if}
          </div>
        </form>
      {:else}
        <div class="skeleton" style="height:240px"></div>
      {/if}
    {:else}
      <div class="done">
        <span class="party"><PartyPopper size={34} /></span>
        <h1>{t('setup.doneTitle')}</h1>
        <p class="lead">{t('setup.doneText')}</p>
        <ul class="checks">
          <li class:ok={done.account}><Check size={16} /> {t('setup.check.account')}{requireLogin ? ` · ${t('setup.locked')}` : ` · ${t('setup.open')}`}</li>
          <li class:ok={done.station}><Check size={16} /> {done.station ? t('setup.check.station') : t('setup.check.stationSkipped')}</li>
          <li class:ok={regState === 'registered'}><Check size={16} /> {regState === 'registered' ? t('setup.check.sip') : done.sip ? t('setup.check.sipPending') : t('setup.check.sipSkipped')}</li>
        </ul>
        <div class="done-actions">
          <button class="btn primary lg" onclick={() => finish('/send')}><PenLine size={18} /> {t('setup.firstFax')}</button>
          <button class="btn lg" onclick={() => finish('/')}><Inbox size={18} /> {t('setup.toApp')}</button>
        </div>
      </div>
    {/if}
  </main>
</div>

<style>
  .setup {
    min-height: 100vh;
    padding: var(--sp-6) var(--sp-4) var(--sp-12);
    background:
      radial-gradient(1000px 420px at 50% -8%, color-mix(in srgb, var(--accent) 11%, transparent), transparent 70%),
      var(--bg);
  }
  .top {
    max-width: 760px;
    margin: 0 auto var(--sp-6);
    display: flex;
    justify-content: space-between;
    align-items: center;
  }
  .lang-switch [aria-pressed='true'] {
    background: var(--bg-active);
  }
  .stepper {
    max-width: 760px;
    margin: 0 auto var(--sp-5);
    padding: 0;
    list-style: none;
    display: flex;
    justify-content: space-between;
    position: relative;
  }
  .stepper::before {
    content: '';
    position: absolute;
    top: 15px;
    left: 8%;
    right: 8%;
    height: 2px;
    background: var(--border);
  }
  .stepper li {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    flex: 1;
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .bubble {
    width: 32px;
    height: 32px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--bg-elev);
    border: 2px solid var(--border-strong);
    color: var(--text-3);
    z-index: 1;
  }
  li.active .bubble {
    border-color: var(--accent);
    color: var(--accent);
    box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 18%, transparent);
  }
  li.active {
    color: var(--text);
    font-weight: 600;
  }
  li.past .bubble {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
  .panel {
    max-width: 760px;
    margin: 0 auto;
    padding: var(--sp-8);
    box-shadow: var(--shadow-md);
  }
  h1 {
    font-size: var(--fs-2xl);
  }
  .lead {
    color: var(--text-2);
    margin: var(--sp-2) 0 var(--sp-6);
    max-width: 600px;
  }
  .langs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-3);
  }
  .lang,
  .opt {
    display: flex;
    gap: var(--sp-3);
    align-items: flex-start;
    text-align: left;
    padding: var(--sp-4);
    border: 1.5px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    cursor: pointer;
    transition:
      border-color var(--dur-fast),
      background var(--dur-fast);
  }
  .lang:hover,
  .opt:hover {
    border-color: var(--border-strong);
  }
  .lang[aria-checked='true'],
  .opt[aria-checked='true'] {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 55%, var(--bg-elev));
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .lang > span:last-child,
  .opt-txt {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .flag {
    width: 40px;
    height: 40px;
    border-radius: 10px;
    display: grid;
    place-items: center;
    background: var(--bg-sunken);
    font-weight: 800;
    font-size: var(--fs-sm);
    flex-shrink: 0;
  }
  .lang[aria-checked='true'] .flag {
    background: var(--accent);
    color: #fff;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
  }
  .choice {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-3);
    margin-top: -8px;
  }
  .opt-ico {
    width: 40px;
    height: 40px;
    border-radius: 10px;
    background: var(--bg-sunken);
    display: grid;
    place-items: center;
    flex-shrink: 0;
    color: var(--text-2);
  }
  .opt[aria-checked='true'] .opt-ico {
    background: var(--accent);
    color: #fff;
  }
  .opt-txt span {
    font-size: var(--fs-sm);
    color: var(--text-2);
  }
  .tag {
    margin-top: 6px;
    font-size: var(--fs-xs) !important;
    color: var(--text-3) !important;
  }
  .help {
    margin-top: -12px;
  }
  .grid-2 .help,
  .form > div .help {
    margin-top: 6px;
  }
  .optl {
    font-weight: 400;
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .pw {
    position: relative;
  }
  .pw .input {
    padding-right: 44px;
  }
  .eye {
    position: absolute;
    right: 4px;
    top: 4px;
  }
  .actions {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: var(--sp-6);
    gap: var(--sp-3);
  }
  .form .actions {
    margin-top: var(--sp-2);
  }
  .reg-box {
    padding: var(--sp-4);
    border-radius: var(--r-lg);
    border: 1px solid var(--border);
    background: var(--surface-2);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .reg-box.ok {
    border-color: color-mix(in srgb, var(--success) 50%, var(--border));
    background: var(--success-soft);
  }
  .reg-box.bad {
    border-color: color-mix(in srgb, var(--danger) 50%, var(--border));
    background: var(--danger-soft);
  }
  .alert {
    background: var(--danger-soft);
    color: var(--danger-soft-text);
    padding: var(--sp-3);
    border-radius: var(--r-md);
    margin-bottom: var(--sp-4);
  }
  .done {
    text-align: center;
    display: flex;
    flex-direction: column;
    align-items: center;
  }
  .done .lead {
    margin-inline: auto;
  }
  .party {
    width: 72px;
    height: 72px;
    border-radius: 22px;
    background: var(--accent);
    color: #fff;
    display: grid;
    place-items: center;
    margin-bottom: var(--sp-4);
    box-shadow: 0 10px 30px color-mix(in srgb, var(--accent) 35%, transparent);
  }
  .checks {
    list-style: none;
    padding: 0;
    margin: 0 0 var(--sp-6);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    text-align: left;
  }
  .checks li {
    display: flex;
    gap: var(--sp-2);
    align-items: center;
    color: var(--text-3);
  }
  .checks li :global(svg) {
    padding: 2px;
    border-radius: 50%;
    background: var(--bg-sunken);
  }
  .checks li.ok {
    color: var(--text);
  }
  .checks li.ok :global(svg) {
    background: var(--success);
    color: #fff;
  }
  .done-actions {
    display: flex;
    gap: var(--sp-3);
    flex-wrap: wrap;
    justify-content: center;
  }
  :global(.spin) {
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (max-width: 640px) {
    .panel {
      padding: var(--sp-5);
    }
    .langs,
    .choice {
      grid-template-columns: 1fr;
    }
    .slabel {
      display: none;
    }
    .stepper li.active .slabel {
      display: block;
    }
  }
</style>
