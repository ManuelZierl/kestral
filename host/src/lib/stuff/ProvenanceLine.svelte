<script lang="ts">
  import type { Artifact } from "$lib/api";
  import { apps } from "$lib/stores/apps";
  import { openActivity } from "$lib/stores/navigation";
  import { capabilityLabel } from "$lib/system/capabilityLabel";

  interface Props {
    artifact: Artifact;
  }

  let { artifact }: Props = $props();

  const producer = $derived(
    $apps.find((app) => app.manifest.app_id === artifact.provenance.produced_by)?.manifest.display_name
      ?? artifact.provenance.produced_by,
  );
</script>

<p class="provenance">
  Made by <strong title={artifact.provenance.produced_by}>{producer}</strong>
  · <time datetime={artifact.provenance.recorded_at}>{new Date(artifact.provenance.recorded_at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</time>
  · <button type="button" title={artifact.provenance.run_id} onclick={() => openActivity(artifact.provenance.run_id)}>View run</button>
  · {capabilityLabel(artifact.provenance.capability)}
</p>

<style>
  .provenance {
    color: var(--color-text-muted);
    margin: 0.75rem 0 0;
    font-size: 0.85rem;
  }
  button {
    border: none;
    background: transparent;
    color: var(--color-accent-text);
    padding: 0;
    min-height: 1.5rem;
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
</style>
