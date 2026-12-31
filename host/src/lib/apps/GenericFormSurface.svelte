<script lang="ts">
  import { isKernelBusy } from "$lib/commandError";
  import {
    availableCapabilitiesFor,
    cancelSurfaceAction,
    closeSurface,
    openSurface,
    submitAction,
    type CapabilityDeclaration,
    type CapabilityUseView,
    type DataScope,
    type JsonObject,
    type SurfaceActionOutcome,
  } from "$lib/api";
  import {
    capabilityAccessBadge,
    capabilityAccessState,
    missingCapabilityWarning,
  } from "$lib/apps/capabilityAccess";
  import {
    collectJsonObject,
    parseJsonObjectInput,
    schemaFields,
    supportsJsonSchemaForm,
  } from "$lib/settings/jsonSchemaFormModel";
  import { readableResult } from "$lib/apps/toolResult";
  import { isRemoteTransport } from "$lib/hostTransport";
  import CreatedFiles from "$lib/stuff/CreatedFiles.svelte";
  import { createdFiles } from "$lib/stuff/createdFiles";
  import { grantsRevision } from "$lib/stores/grants";
  import { openActivity, openArtifact } from "$lib/stores/navigation";

  interface Props {
    appId: string;
    surface: string;
    capability: CapabilityDeclaration;
    /** Label of the submit button, usually the form's title. */
    actionLabel?: string;
    onOutcome: (outcome: SurfaceActionOutcome) => void;
  }

  let { appId, surface, capability, actionLabel = "Run", onOutcome }: Props = $props();

  const scalarFormSupported = $derived(supportsJsonSchemaForm(capability.input_schema));
  const fields = $derived(scalarFormSupported ? schemaFields(capability.input_schema) : []);
  const inputSchema = $derived(JSON.stringify(capability.input_schema, null, 2));
  const inputSchemaFingerprint = $derived(JSON.stringify(capability.input_schema));
  const formIdentity = $derived(
    `${appId}\u0000${surface}\u0000${capability.name}\u0000${inputSchemaFingerprint}`,
  );
  const jsonGuidanceId = $derived(`${appId}-${surface}-${capability.name}-json-guidance`);
  const jsonSchemaId = $derived(`${appId}-${surface}-${capability.name}-json-schema`);
  let values = $state<Record<string, string>>({});
  let rawInput = $state("{}");
  let submitting = $state(false);
  let elapsedSeconds = $state(0);
  // Set once the host has started the Run, which is what makes it cancellable.
  let cancel = $state<(() => Promise<void>) | null>(null);
  let error = $state<string | null>(null);
  let lastOutcome = $state<SurfaceActionOutcome | null>(null);
  let availableCapabilities = $state<CapabilityUseView[]>([]);
  const readable = $derived(
    lastOutcome?.result.kind === "completed" ? readableResult(lastOutcome.result.result) : null,
  );
  let capabilityRequestId = 0;
  let submissionRequestId = 0;

  function invocationDataScope(provider: string, inputSchema: JsonObject): DataScope {
    const annotation = inputSchema["x-kestral-managed-data-export"];
    if (
      annotation !== null &&
      typeof annotation === "object" &&
      !Array.isArray(annotation) &&
      typeof annotation.collection === "string" &&
      annotation.collection.length > 0
    ) {
      return {
        kind: "resources",
        resource_ids: [`app-data:${provider}:${annotation.collection}`],
      };
    }
    return { kind: "none" };
  }

  const requiredDataScope = $derived(invocationDataScope(appId, capability.input_schema));
  const access = $derived(capabilityAccessState(
    availableCapabilities,
    appId,
    capability.name,
    requiredDataScope,
  ));
  const accessBadge = $derived(capabilityAccessBadge(access.grantCondition));
  const missingWarning = $derived(missingCapabilityWarning(appId, capability.name));

  $effect(() => {
    appId;
    capability.name;
    $grantsRevision;
    void loadAvailableCapabilities();
  });

  // Reset transient form state when the surface switches to a different app or
  // capability. Form instances are reused across capabilities that share a
  // surface name, so without this a stale value (or error) could be submitted
  // against a different capability's schema. Deliberately not tracking
  // `$grantsRevision`, so a grant change never wipes in-progress input.
  $effect(() => {
    formIdentity;
    submissionRequestId += 1;
    values = {};
    rawInput = "{}";
    submitting = false;
    error = null;
    lastOutcome = null;
    return () => {
      submissionRequestId += 1;
    };
  });

  // The desktop shell must not navigate to a result page itself.
  async function openLink(event: MouseEvent, url: string) {
    if (isRemoteTransport()) return;
    event.preventDefault();
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
  }

  async function loadAvailableCapabilities() {
    const requestId = ++capabilityRequestId;
    try {
      const next = await availableCapabilitiesFor(appId);
      if (requestId !== capabilityRequestId) return;
      availableCapabilities = next;
    } catch (failure) {
      if (requestId !== capabilityRequestId) return;
      if (!isKernelBusy(failure)) {
        error = String(failure);
      }
    }
  }

  function isInvocationStart(value: unknown): value is { run_id: string } {
    return typeof value === "object" && value !== null
      && "kind" in value && value.kind === "invocation-start"
      && "run_id" in value && typeof value.run_id === "string";
  }

  async function cancelRun() {
    const stop = cancel;
    if (!stop) return;
    cancel = null;
    try {
      await stop();
    } catch (failure) {
      error = String(failure);
    }
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (submitting) return;
    if (!access.available) {
      error = missingWarning;
      return;
    }
    const submittedFormIdentity = formIdentity;
    const submittedAppId = appId;
    const submittedSurface = surface;
    const submittedCapabilityName = capability.name;
    const submittedSchema = JSON.parse(inputSchemaFingerprint) as JsonObject;
    const submittedDataScope = invocationDataScope(submittedAppId, submittedSchema);
    const submittedScalarFormSupported = scalarFormSupported;
    const submittedValues = { ...values };
    const submittedRawInput = rawInput;
    const submittedMissingWarning = missingWarning;
    const submittedOnOutcome = onOutcome;
    const requestId = ++submissionRequestId;
    const isCurrent = () => requestId === submissionRequestId && formIdentity === submittedFormIdentity;
    error = null;
    lastOutcome = null;
    let input: JsonObject;
    try {
      input = submittedScalarFormSupported
        ? collectJsonObject(submittedSchema, submittedValues)
        : parseJsonObjectInput(submittedRawInput);
    } catch (failure) {
      error = String((failure as Error).message);
      return;
    }
    submitting = true;
    elapsedSeconds = 0;
    cancel = null;
    let cancelled = false;
    const startedAt = Date.now();
    const clock = setInterval(() => {
      if (isCurrent()) elapsedSeconds = Math.floor((Date.now() - startedAt) / 1000);
    }, 1000);
    let binding: Awaited<ReturnType<typeof openSurface>> | null = null;
    try {
      binding = await openSurface(submittedAppId, submittedSurface);
      if (!isCurrent()) return;
      const opened = binding;
      const outcome = await submitAction(binding, {
        capability: { provider: submittedAppId, capability: submittedCapabilityName },
        input,
        data_scope: submittedDataScope,
        goal: `Invoke ${submittedAppId}/${submittedCapabilityName}`,
      }, (progress) => {
        if (isCurrent() && isInvocationStart(progress)) {
          const runId = progress.run_id;
          cancel = () => {
            cancelled = true;
            return cancelSurfaceAction(opened, runId);
          };
        }
      });
      if (!isCurrent()) return;
      if (cancelled && outcome.result.kind !== "completed") {
        // The call was already on its way, so nothing can promise it did nothing.
        error = "Cancelled. The tool may already have done some of the work.";
        submittedOnOutcome(outcome);
        return;
      }
      lastOutcome = outcome;
      if (outcome.result.kind === "refused") {
        error =
          outcome.result.reason === "approval-denied"
            ? "The request was denied in trusted chrome."
            : submittedMissingWarning;
        return;
      }
      if (outcome.result.kind === "failed") {
        error = outcome.result.error;
        submittedOnOutcome(outcome);
        return;
      }
      submittedOnOutcome(outcome);
    } catch (failure) {
      if (isCurrent()) error = String(failure);
    } finally {
      clearInterval(clock);
      if (isCurrent()) cancel = null;
      if (binding) {
        try {
          await closeSurface(binding);
        } catch (failure) {
          if (isCurrent() && !error) error = String(failure);
        }
      }
      if (isCurrent()) submitting = false;
    }
  }
</script>

<form onsubmit={submit}>
  <div class="meta">
    {#if accessBadge}
      <span class="badge">{accessBadge}</span>
    {/if}
    {#if !access.available}
      <p class="warning">{missingWarning}</p>
    {/if}
  </div>
  {#if scalarFormSupported}
    {#each fields as field}
      <label class:boolean={field.type === "boolean"}>
        {#if field.type === "boolean"}
          <input
            type="checkbox"
            checked={values[field.name] === "true"}
            disabled={!access.available || submitting}
            aria-label={field.title}
            onchange={(event) => (values[field.name] = event.currentTarget.checked ? "true" : "false")}
          />
        {/if}
        <span>{field.title}{#if field.required}<span class="required" aria-hidden="true"> *</span>{/if}</span>
        {#if field.options}
          <select
            bind:value={values[field.name]}
            disabled={!access.available || submitting}
            aria-label={field.title}
            aria-required={field.required}
          >
            <option value={undefined}>{field.required ? "Choose…" : "Not set"}</option>
            {#each field.options as option (option)}
              <option value={option}>{option}</option>
            {/each}
          </select>
        {:else if field.type === "string" && field.input === "multiline"}
          <textarea
            bind:value={values[field.name]}
            disabled={!access.available || submitting}
            aria-label={field.title}
            aria-required={field.required}
          ></textarea>
        {:else if field.type !== "boolean"}
          <input
            bind:value={values[field.name]}
            inputmode={field.type === "integer" ? "numeric" : field.type === "number" ? "decimal" : undefined}
            disabled={!access.available || submitting}
            aria-label={field.title}
            aria-required={field.required}
          />
        {/if}
        {#if field.description}<small>{field.description}</small>{/if}
      </label>
    {/each}
  {:else}
    <div class="structured-input">
      <p id={jsonGuidanceId}>
        This capability uses structured input that the simple field editor cannot represent.
        Enter a JSON object matching its input schema.
      </p>
      <label>
        Structured JSON input
        <textarea
          bind:value={rawInput}
          disabled={!access.available || submitting}
          aria-describedby={jsonGuidanceId}
          aria-details={jsonSchemaId}
          spellcheck={false}
        ></textarea>
      </label>
      <details id={jsonSchemaId}>
        <summary>View input schema</summary>
        <pre>{inputSchema}</pre>
      </details>
    </div>
  {/if}
  <div class="submit-row">
    <button type="submit" disabled={submitting || !access.available}>
      {submitting ? "Running…" : actionLabel}
    </button>
    {#if submitting}
      <span class="elapsed">{elapsedSeconds} s</span>
      {#if cancel}
        <button type="button" class="cancel" onclick={() => void cancelRun()}>Cancel</button>
      {/if}
    {/if}
  </div>
  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}
  {#if lastOutcome}
    <section class="outcome" aria-label="Latest action outcome">
      <div class="outcome-heading" role="status">
        <strong>
          {lastOutcome.result.kind === "completed"
            ? "Action completed"
            : lastOutcome.result.kind === "failed"
              ? "Action failed"
              : "Action not run"}
        </strong>
        <span>Run
          <button type="button" class="link" title="Show this run in System" onclick={() => openActivity(lastOutcome!.run_id)}>
            <code>{lastOutcome.run_id}</code>
          </button>
        </span>
      </div>
      {#if lastOutcome.result.kind === "completed"}
        {#each lastOutcome.result.artifacts as artifact (artifact.artifact_id)}
          {@const created = createdFiles(artifact)}
          {#if created}<CreatedFiles {created} />{/if}
        {/each}
        {#if readable?.kind === "text"}
          <p class="result-text">{readable.text}</p>
        {:else if readable?.kind === "links"}
          <ol class="result-links">
            {#each readable.links as item}
              <li>
                <a href={item.url} target="_blank" rel="noopener noreferrer" onclick={(event) => void openLink(event, item.url)}>{item.title}</a>
                <small>{item.host}</small>
                {#if item.summary}<p>{item.summary}</p>{/if}
              </li>
            {/each}
          </ol>
        {/if}
        <details open={!readable}>
          <summary>Returned result</summary>
          <pre>{JSON.stringify(lastOutcome.result.result, null, 2)}</pre>
        </details>
        {#if lastOutcome.result.artifacts.length > 0}
          <div class="artifacts">
            <strong>Artifacts</strong>
            <ul>
              {#each lastOutcome.result.artifacts as artifact (artifact.artifact_id)}
                <li>
                  <span>{artifact.title} <small>({artifact.artifact_type})</small></span>
                  <button type="button" class="link" title="Open in Artifacts" onclick={() => openArtifact(artifact.artifact_id)}>
                    <code>{artifact.artifact_id}</code>
                  </button>
                </li>
              {/each}
            </ul>
          </div>
        {/if}
      {/if}
    </section>
  {/if}
</form>

<style>
  form {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.75rem;
    justify-items: start;
  }
  form > label,
  .meta,
  .warning,
  .error {
    width: 100%;
  }
  .meta {
    display: grid;
    gap: 0.5rem;
  }
  .badge {
    width: fit-content;
    border-radius: 999px;
    padding: 0.2rem 0.55rem;
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    font-size: 0.78rem;
    font-weight: 700;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.82rem;
  }
  label.boolean {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    column-gap: 0.5rem;
    min-height: 1.5rem;
  }
  label.boolean small {
    grid-column: 2;
  }
  label small {
    color: var(--color-text-muted);
  }
  .result-text {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .result-links {
    margin: 0;
    padding-left: 1.25rem;
    display: grid;
    gap: 0.75rem;
    overflow-wrap: anywhere;
  }
  .result-links li {
    display: list-item;
  }
  .submit-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.6rem;
  }
  .elapsed {
    color: var(--color-text-muted);
    font-variant-numeric: tabular-nums;
  }
  .submit-row .cancel {
    border: 1px solid var(--color-border-strong);
    background: var(--color-surface-raised);
    color: var(--color-text);
  }
  button.link {
    border: none;
    background: transparent;
    color: var(--color-accent-text);
    padding: 0.2rem 0;
    text-decoration: underline;
    min-height: 1.5rem;
  }
  .result-links a {
    color: var(--color-accent);
  }
  .result-links small {
    margin-left: 0.4rem;
  }
  .result-links p {
    margin: 0.2rem 0 0;
  }
  .required {
    color: var(--color-danger-text);
  }
  input:not([type="checkbox"]),
  select {
    width: 100%;
    background: var(--color-surface);
    color: var(--color-text);
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    padding: 0.45rem 0.55rem;
  }
  .structured-input {
    display: grid;
    gap: 0.6rem;
    width: 100%;
  }
  .structured-input p {
    margin: 0;
    color: var(--color-text-muted);
  }
  .structured-input label {
    width: 100%;
  }
  textarea,
  pre {
    width: 100%;
    margin: 0;
    border: 1px solid var(--color-border-strong);
    border-radius: 8px;
    padding: 0.65rem;
    background: var(--color-surface);
    color: var(--color-text);
    font-family: ui-monospace, SFMono-Regular, Consolas, "Liberation Mono", monospace;
    font-size: 0.82rem;
    line-height: 1.45;
  }
  textarea {
    min-height: 9rem;
    resize: vertical;
  }
  pre {
    margin-top: 0.5rem;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  summary {
    width: fit-content;
    cursor: pointer;
    color: var(--color-text-muted);
  }
  button {
    border: none;
    border-radius: 8px;
    background: var(--color-accent);
    color: var(--color-accent-contrast);
    padding: 0.55rem 0.9rem;
  }
  .error {
    color: var(--color-danger-text);
    margin: 0;
  }
  .outcome {
    box-sizing: border-box;
    min-width: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.65rem;
    width: 100%;
    padding: 0.75rem;
    border: 1px solid var(--color-border-strong);
    border-radius: 10px;
    background: var(--color-surface-raised);
  }
  .outcome-heading,
  .outcome li {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0.4rem 0.8rem;
  }
  .outcome-heading span,
  .outcome small {
    color: var(--color-text-muted);
  }
  .outcome ul {
    display: grid;
    gap: 0.35rem;
    margin: 0.35rem 0 0;
    padding-left: 1.25rem;
  }
  .warning {
    margin: 0;
    color: var(--color-warning-text);
    background: var(--color-warning-soft);
    border: 1px solid var(--color-warning-border);
    border-radius: 10px;
    padding: 0.75rem;
  }
</style>
