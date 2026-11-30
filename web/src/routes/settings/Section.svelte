<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    description?: string;
    id?: string;
    children: Snippet;
    actions?: Snippet;
  }
  let { title, description, id, children, actions }: Props = $props();
</script>

<section class="sec card" {id} aria-labelledby={id ? `${id}-h` : undefined}>
  <div class="intro">
    <h2 id={id ? `${id}-h` : undefined}>{title}</h2>
    {#if description}<p>{description}</p>{/if}
    {#if actions}<div class="acts">{@render actions()}</div>{/if}
  </div>
  <div class="content">
    {@render children()}
  </div>
</section>

<style>
  .sec {
    display: grid;
    grid-template-columns: minmax(180px, 260px) minmax(0, 1fr);
    gap: var(--sp-6);
    padding: var(--sp-6);
  }
  .intro h2 {
    font-size: var(--fs-lg);
  }
  .intro p {
    color: var(--text-3);
    font-size: var(--fs-md);
    margin-top: 6px;
  }
  .acts {
    margin-top: var(--sp-4);
    display: flex;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .content {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
    min-width: 0;
  }
  @media (max-width: 1180px) {
    .sec {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--sp-4);
      padding: var(--sp-5);
    }
  }
  @media (max-width: 520px) {
    .sec {
      padding: var(--sp-4);
    }
  }
</style>
