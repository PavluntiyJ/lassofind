<script lang="ts">
let { id, size = 16 }: { id: string; size?: number } = $props();
</script>

<!-- Monochrome marks remain legible on system accent colours. Keep in sync
     with the native toolbar in overlay/layer/paint.rs. -->
<svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor"
  stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  {#if id === "google_lens"}
    <path d="M2 6V4a2 2 0 0 1 2-2h2m4 0h2a2 2 0 0 1 2 2v2M2 10v2a2 2 0 0 0 2 2h2"/>
    <circle cx="8" cy="8" r="2.4"/>
    <circle cx="13" cy="13" r="1.5" fill="currentColor" stroke="none"/>
  {:else if id === "yandex"}
    <path d="M11 14V2H8a3.5 3.5 0 0 0 0 7h3M8 9l-4 5"/>
  {:else if id === "bing"}
    <path d="M4 2v10l3 2 6-4-1-3-4-2 2 4-6 3Z"/>
  {:else if id === "saucenao"}
    <path d="M12 4C10 1 4 2 4 5c0 4 8 2 8 6 0 3-6 4-8 1"/>
  {:else if id === "tineye"}
    <path d="M1 8Q8-2 15 8Q8 18 1 8Z"/>
    <circle cx="8" cy="8" r="2"/>
  {:else}
    <circle cx="7" cy="7" r="4"/>
    <path d="m10 10 3 3"/>
  {/if}
</svg>
