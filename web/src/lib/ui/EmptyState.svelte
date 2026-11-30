<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    text?: string;
    illustration?: 'inbox' | 'outbox' | 'search' | 'phonebook' | 'journal' | 'line' | 'pages' | 'generic';
    children?: Snippet;
    compact?: boolean;
  }
  let { title, text, illustration = 'generic', children, compact = false }: Props = $props();
</script>

<div class="empty" class:compact>
  <svg class="illu" viewBox="0 0 160 120" aria-hidden="true">
    <ellipse cx="80" cy="106" rx="56" ry="6" fill="var(--bg-sunken)" />
    {#if illustration === 'inbox'}
      <rect x="40" y="30" width="80" height="62" rx="8" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="2" />
      <path d="M40 66h24l6 10h20l6-10h24" fill="none" stroke="var(--border-strong)" stroke-width="2" />
      <rect x="56" y="14" width="48" height="40" rx="3" fill="var(--paper)" stroke="var(--border-strong)" stroke-width="2" />
      <path d="M64 26h32M64 34h24M64 42h28" stroke="var(--accent)" stroke-width="3" stroke-linecap="round" opacity=".7" />
    {:else if illustration === 'outbox'}
      <path d="M34 60 126 22 104 98 78 74z" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="2" stroke-linejoin="round" />
      <path d="M78 74 126 22 66 66" fill="none" stroke="var(--accent)" stroke-width="2.5" stroke-linejoin="round" />
      <path d="M66 66v22l12-14" fill="var(--accent-soft)" stroke="var(--accent)" stroke-width="2" stroke-linejoin="round" />
    {:else if illustration === 'search'}
      <circle cx="72" cy="54" r="26" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="3" />
      <path d="m91 73 22 22" stroke="var(--accent)" stroke-width="6" stroke-linecap="round" />
      <path d="M62 50h20M62 58h14" stroke="var(--border-strong)" stroke-width="3" stroke-linecap="round" />
    {:else if illustration === 'phonebook'}
      <rect x="48" y="18" width="64" height="80" rx="6" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="2" />
      <rect x="42" y="18" width="12" height="80" rx="4" fill="var(--accent)" opacity=".85" />
      <circle cx="82" cy="46" r="10" fill="var(--accent-soft)" stroke="var(--accent)" stroke-width="2" />
      <path d="M66 76c4-10 28-10 32 0" fill="none" stroke="var(--accent)" stroke-width="2" stroke-linecap="round" />
    {:else if illustration === 'journal'}
      <rect x="38" y="20" width="84" height="78" rx="6" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="2" />
      {#each [0, 1, 2, 3] as i (i)}
        <circle cx="52" cy={38 + i * 16} r="4" fill={i === 1 ? 'var(--accent)' : 'var(--border-strong)'} />
        <path d="M62 {38 + i * 16}h46" stroke="var(--border-strong)" stroke-width="3" stroke-linecap="round" />
      {/each}
    {:else if illustration === 'line'}
      <rect x="30" y="44" width="56" height="42" rx="8" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="2" />
      <rect x="40" y="54" width="20" height="6" rx="2" fill="var(--border-strong)" />
      <circle cx="74" cy="57" r="3" fill="var(--dot-warn)" />
      <path d="M86 64c14 0 14-24 30-24" fill="none" stroke="var(--accent)" stroke-width="2.5" stroke-dasharray="5 5" />
      <rect x="112" y="26" width="22" height="30" rx="4" fill="var(--accent-soft)" stroke="var(--accent)" stroke-width="2" />
    {:else if illustration === 'pages'}
      <rect x="54" y="20" width="56" height="74" rx="3" fill="var(--paper)" stroke="var(--border-strong)" stroke-width="2" transform="rotate(-6 82 57)" />
      <rect x="58" y="16" width="56" height="74" rx="3" fill="var(--paper)" stroke="var(--border-strong)" stroke-width="2" />
      <path d="M68 30h36M68 38h28M68 46h32M68 54h20" stroke="var(--border-strong)" stroke-width="3" stroke-linecap="round" />
      <circle cx="108" cy="82" r="14" fill="var(--accent)" />
      <path d="M108 75v14M101 82h14" stroke="#fff" stroke-width="3" stroke-linecap="round" />
    {:else}
      <rect x="46" y="22" width="68" height="72" rx="8" fill="var(--bg-elev)" stroke="var(--border-strong)" stroke-width="2" />
      <path d="M60 44h40M60 56h28M60 68h34" stroke="var(--border-strong)" stroke-width="3" stroke-linecap="round" />
    {/if}
  </svg>
  <h3>{title}</h3>
  {#if text}<p>{text}</p>{/if}
  {#if children}<div class="actions">{@render children()}</div>{/if}
</div>

<style>
  .empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    padding: var(--sp-12) var(--sp-6);
    gap: var(--sp-2);
  }
  .empty.compact {
    padding: var(--sp-6) var(--sp-4);
  }
  .illu {
    width: 160px;
    height: 120px;
    margin-bottom: var(--sp-2);
  }
  .compact .illu {
    width: 112px;
    height: 84px;
  }
  h3 {
    font-size: var(--fs-lg);
  }
  p {
    color: var(--text-3);
    max-width: 420px;
    font-size: var(--fs-md);
  }
  .actions {
    margin-top: var(--sp-3);
    display: flex;
    gap: var(--sp-2);
    flex-wrap: wrap;
    justify-content: center;
  }
</style>
