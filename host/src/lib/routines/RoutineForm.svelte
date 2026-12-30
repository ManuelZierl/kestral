<script lang="ts">
  import { appDataName, hostActionTitle } from "$lib/chrome/approvalSubjects";
  import { onMount, untrack } from "svelte";
  import { listConnectorConfigs, listFileResources, type ConnectorConfigView, type DataScope, type FileResourceView, type JsonObject } from "$lib/api";
  import { humanName } from "$lib/apps/humanName";
  import { dataScopeCovers, scopeCovers } from "$lib/apps/appMetadata";
  import { isInternalPrincipal } from "$lib/identities/principals";
  import {
    collectJsonObject,
    parseJsonObjectInput,
    schemaFields,
    supportsJsonSchemaForm,
    toInputValue,
  } from "$lib/settings/jsonSchemaFormModel";
  import { apps, refreshApps } from "$lib/stores/apps";
  import { artifacts } from "$lib/stores/artifacts";
  import { grants, issueEditorGrantAndRefresh } from "$lib/stores/grants";
  import {
    APP_DATA_CHANGE_KINDS,
    listNoticeChannels,
    previewRoutine,
    RESOURCE_FILTER_TOPIC,
    ROUTINE_EVENT_TOPICS,
    validateRoutineSpec,
    type NoticeEvent,
    type Routine,
    type RoutineIdentity,
    type RoutinePreview,
    type RoutineSpec,
  } from "$lib/routinesApi";
  import type { AppDataChangeKind } from "$lib/api";
  import { CONDITION_NAMES } from "$lib/chrome/approvalLanguage";
  import { FILE_BROKER_APP_ID, TIME_UNITS } from "./constants";
  import { NOTICE_EVENTS } from "./notices";
  import { decodeText, encodeText } from "./fileText";
  import { dailyClock, dailyCron, localTime, splitSeconds } from "./schedule";

  interface Props {
    identities: RoutineIdentity[];
    /** The routine being edited, or null for a new one. */
    routine: Routine | null;
    save: (spec: RoutineSpec) => Promise<void>;
    cancel: () => void;
  }

  let { identities, routine, save, cancel }: Props = $props();
  // The form keeps its own copy, so a refresh of the list never overwrites typing.
  const initial = untrack(() => routine?.spec ?? null);

  const interval = initial?.trigger.kind === "interval" ? splitSeconds(initial.trigger.seconds) : null;
  const daily = initial?.trigger.kind === "cron" ? dailyClock(initial.trigger.expression) : null;
  const event = initial?.trigger.kind === "event" ? initial.trigger : null;
  const window = splitSeconds(initial?.budget.window_seconds ?? 86400);
  const wait = splitSeconds(initial?.approval_ttl_seconds ?? 3600);

  let name = $state(initial?.name ?? "");
  let identityId = $state(initial?.identity_id ?? "");
  let provider = $state(initial?.capability.provider ?? "");
  let action = $state(initial?.capability.capability ?? "");
  let values = $state<Record<string, string>>(
    Object.fromEntries(Object.entries(initial?.input ?? {}).map(([key, value]) => [key, toInputValue(value)])),
  );
  let instruction = $state(firstUserMessage(initial?.input));
  let profile = $state(typeof initial?.input.profile === "string" ? initial.input.profile : "");
  let asJson = $state(false);
  let json = $state(JSON.stringify(initial?.input ?? {}, null, 2));
  let extraResources = $state(initial?.data_scope.kind === "resources" ? initial.data_scope.resource_ids.join(", ") : "");

  let repeat = $state<"every" | "daily" | "cron" | "new-file" | "event">(
    !initial ? "every"
      : interval ? "every"
      : daily ? "daily"
      : initial.trigger.kind === "cron" ? "cron"
      : event?.topic === RESOURCE_FILTER_TOPIC && event.change_kinds?.join() === "created" && event.resource_ref ? "new-file"
      : "event",
  );
  let everyCount = $state(interval?.count ?? 1);
  let everyUnit = $state<number>(interval?.unit ?? 3600);
  let dailyAt = $state(daily ?? "08:00");
  let cron = $state(initial?.trigger.kind === "cron" ? initial.trigger.expression : "0 * * * *");
  let topic = $state(event?.topic ?? RESOURCE_FILTER_TOPIC);
  let watched = $state(event?.resource_ref ?? "");
  let changeKinds = $state<AppDataChangeKind[]>(event?.change_kinds ?? []);

  let maxRuns = $state(initial?.budget.max_runs ?? 100);
  let windowCount = $state(window.count);
  let windowUnit = $state(window.unit);
  let maxConcurrent = $state(initial?.budget.max_concurrent ?? 1);
  // Enough for an agent to use a few tools; grants still decide which ones.
  let maxChildren = $state(initial?.budget.max_children ?? 20);
  let maxFailures = $state(initial?.budget.max_failures ?? 5);
  let waitCount = $state(wait.count);
  let waitUnit = $state(wait.unit);

  let notifyEvents = $state<NoticeEvent[]>(initial?.notify?.events ?? []);
  let notifyName = $state(initial?.notify?.show_name ?? false);
  let canNotify = $state(true);

  let resources = $state<FileResourceView[]>([]);
  let connectors = $state<ConnectorConfigView[]>([]);
  let preview = $state<RoutinePreview | null>(null);
  let formError = $state<string | null>(null);
  let saving = $state(false);
  let grantCondition = $state<"requires-approval" | "silent">("requires-approval");

  onMount(() => {
    void refreshApps().catch(() => {});
    void Promise.resolve(listNoticeChannels())
      .then((channels) => (canNotify = (channels ?? []).some(({ allowed }) => allowed)), () => {});
    void listFileResources().then((next) => (resources = next ?? []), () => {});
    void listConnectorConfigs().then((next) => (connectors = next ?? []), () => {});
  });

  function firstUserMessage(input: JsonObject | undefined): string {
    const messages = input?.messages;
    const first = Array.isArray(messages) ? messages[0] : null;
    return first && typeof first === "object" && !Array.isArray(first) && typeof first.content === "string"
      ? first.content
      : "";
  }

  const targets = $derived($apps.filter((app) =>
    !isInternalPrincipal(app.manifest.app_id) && app.manifest.capabilities.length > 0));
  const target = $derived(targets.find((app) => app.manifest.app_id === provider));
  const declaration = $derived(target?.manifest.capabilities.find((capability) => capability.name === action));
  const identity = $derived(identities.find((entry) => entry.id === identityId));
  const properties = $derived(Object.keys((declaration?.input_schema.properties ?? {}) as JsonObject));
  const takesMessages = $derived(properties.includes("messages"));
  const takesProfile = $derived(takesMessages && properties.includes("profile"));
  const fields = $derived(
    declaration && !takesMessages && supportsJsonSchemaForm(declaration.input_schema, { omitNull: true })
      ? schemaFields(declaration.input_schema)
      : null,
  );
  const takesNothing = $derived(properties.length === 0 && !declaration?.input_schema.required);
  const useJson = $derived(asJson || !declaration || (!takesMessages && !takesNothing && !fields));
  const holder = $derived(identityId || "routines");

  function currentInput(): JsonObject {
    if (useJson) return parseJsonObjectInput(json);
    if (takesMessages) {
      const chosen = identity?.profile_id ?? profile;
      return {
        messages: [{ role: "user", content: instruction }],
        ...(takesProfile && chosen ? { profile: chosen } : {}),
      };
    }
    if (takesNothing) return {};
    return collectJsonObject(declaration!.input_schema, values);
  }

  function seconds(count: number, unit: number): number {
    return Math.round(count * unit);
  }

  function trigger(): RoutineSpec["trigger"] {
    if (repeat === "every") return { kind: "interval", seconds: seconds(everyCount, everyUnit) };
    if (repeat === "daily") return { kind: "cron", expression: dailyCron(dailyAt) };
    if (repeat === "cron") return { kind: "cron", expression: cron };
    if (repeat === "new-file") {
      return { kind: "event", topic: RESOURCE_FILTER_TOPIC, resource_ref: watched || null, change_kinds: ["created"] };
    }
    const filtered = topic === RESOURCE_FILTER_TOPIC;
    return {
      kind: "event",
      topic,
      resource_ref: filtered && watched.trim() ? watched.trim() : null,
      change_kinds: filtered && changeKinds.length > 0 ? changeKinds : null,
    };
  }

  function spec(scope: DataScope | null): RoutineSpec {
    const ids = extraResources.split(",").map((id) => id.trim()).filter(Boolean);
    return {
      name,
      identity_id: identityId || null,
      capability: { provider, capability: action },
      input: currentInput(),
      data_scope: scope ?? (ids.length ? { kind: "resources", resource_ids: ids } : { kind: "none" }),
      trigger: trigger(),
      budget: {
        max_runs: maxRuns,
        window_seconds: seconds(windowCount, windowUnit),
        max_concurrent: maxConcurrent,
        max_children: maxChildren,
        max_failures: maxFailures,
      },
      approval_ttl_seconds: seconds(waitCount, waitUnit),
      ...(notifyEvents.length ? { notify: { events: notifyEvents, show_name: notifyName } } : {}),
    };
  }

  // The host says which resources these inputs touch and when the first run is.
  let previewVersion = 0;
  $effect(() => {
    let draft: RoutineSpec;
    try {
      draft = spec(null);
    } catch {
      preview = null;
      return;
    }
    const version = ++previewVersion;
    if (!draft.capability.provider || !draft.capability.capability) {
      preview = null;
      return;
    }
    const timer = setTimeout(() => {
      void Promise.resolve(previewRoutine(draft)).then(
        (next) => { if (version === previewVersion) preview = next ?? null; },
        () => { if (version === previewVersion) preview = null; },
      );
    }, 250);
    return () => clearTimeout(timer);
  });

  function resourceName(id: string): string {
    const file = resources.find((resource) => resource.resource_id === id);
    if (file) return file.display_name;
    return appDataName(id, (appId) => $apps.find((app) => app.manifest.app_id === appId)?.manifest.display_name) ?? id;
  }

  const neededScope = $derived<DataScope>(
    preview?.data_scope ?? (extraResources.trim()
      ? { kind: "resources", resource_ids: extraResources.split(",").map((id) => id.trim()).filter(Boolean) }
      : { kind: "none" }),
  );
  const permitted = $derived(!declaration || $grants.some((grant) =>
    grant.holder === holder
    && grant.status === "active"
    && scopeCovers({ kind: "exact-capability", provider, capability: action }, grant.scope)
    && dataScopeCovers(neededScope, grant.data_scope)));

  async function grant() {
    formError = null;
    try {
      // Trusted chrome asks the owner; this only states exactly what the routine needs.
      await issueEditorGrantAndRefresh({
        holder,
        scope: { kind: "exact-capability", provider, capability: action },
        data_scope: neededScope,
        condition: grantCondition,
        duration: { kind: "non-expiring" },
        reason: `Routine ${name.trim() || "without a name"}`,
        allow_all_provider_scope: false,
        acknowledge_less_interactive_mcp: false,
      });
    } catch (failure) {
      formError = String(failure);
    }
  }

  async function submit() {
    let draft: RoutineSpec;
    try {
      // Ask again at save time, so a quick submit cannot store a stale scope.
      const unsaved = spec(null);
      const latest = provider && action ? await previewRoutine(unsaved) : null;
      draft = spec(latest?.data_scope ?? null);
    } catch (failure) {
      formError = failure instanceof Error ? failure.message : String(failure);
      return;
    }
    formError = validateRoutineSpec(draft);
    if (formError) return;
    saving = true;
    try {
      await save(draft);
    } catch (failure) {
      formError = String(failure);
    } finally {
      saving = false;
    }
  }
</script>

<form class="card form" novalidate onsubmit={(submitted) => { submitted.preventDefault(); void submit(); }}>
  <h3>{routine ? `Edit ${routine.spec.name}` : "New routine"}</h3>
  <label>Name <input bind:value={name} placeholder="Morning summary" /></label>
  <label>Run as
    <select bind:value={identityId}>
      <option value="">Routines, with its own permissions</option>
      {#each identities as entry (entry.id)}
        <option value={entry.id}>{entry.display_name} ({entry.zone})</option>
      {/each}
    </select>
  </label>
  <div class="two-col">
    <label>App
      <select bind:value={provider} onchange={() => { action = ""; values = {}; json = "{}"; extraResources = ""; }}>
        <option value="" disabled>Choose an app</option>
        {#each targets as app (app.manifest.app_id)}
          <option value={app.manifest.app_id}>{app.manifest.display_name}</option>
        {/each}
      </select>
    </label>
    <label>Action
      <select bind:value={action} disabled={!target} onchange={() => { values = {}; json = "{}"; }}>
        <option value="" disabled>Choose an action</option>
        {#each target?.manifest.capabilities ?? [] as capability (capability.name)}
          <option value={capability.name}>{hostActionTitle({ provider, capability: capability.name }) ?? humanName(capability.name)}</option>
        {/each}
      </select>
    </label>
  </div>
  {#if declaration}<p class="help">{declaration.description}</p>{/if}

  {#if declaration}
    {#if useJson}
      <label>Inputs (JSON) <textarea bind:value={json} rows="4" spellcheck="false"></textarea></label>
    {:else if takesMessages}
      <label>What should it do? <textarea bind:value={instruction} rows="3"></textarea></label>
      {#if takesProfile && !identity}
        <label>Model
          <select bind:value={profile}>
            <option value="">Default</option>
            {#each connectors as connector (connector.id)}
              <option value={connector.id}>{connector.id} · {connector.default_model}</option>
            {/each}
          </select>
        </label>
      {/if}
    {:else}
      {#each fields ?? [] as field (field.name)}
        {@const text = field.name === "content_base64" && provider === FILE_BROKER_APP_ID ? decodeText(values[field.name] ?? "") : null}
        {@const label = text !== null ? "Text to write"
          : field.name === "resource_id" && provider === FILE_BROKER_APP_ID ? "File or folder"
          : field.title === field.name ? humanName(field.name) : field.title}
        <label class:check={field.type === "boolean"}>
          <span>{label}{field.required ? " *" : ""}</span>
          {#if field.type === "boolean"}
            <input type="checkbox" checked={values[field.name] === "true"} onchange={(changed) => (values[field.name] = changed.currentTarget.checked ? "true" : "false")} />
          {:else if field.name === "resource_id" && provider === FILE_BROKER_APP_ID}
            <select bind:value={values[field.name]}>
              <option value="">Choose a file or folder</option>
              {#each resources as resource (resource.resource_id)}
                <option value={resource.resource_id}>{resource.display_name} ({resource.kind})</option>
              {/each}
            </select>
          {:else if field.name === "artifact_id"}
            <select bind:value={values[field.name]}>
              <option value="">Choose an artifact</option>
              {#each $artifacts as artifact (artifact.artifact_id)}
                <option value={artifact.artifact_id}>{artifact.title}</option>
              {/each}
            </select>
          {:else if text !== null}
            <textarea value={text} rows="4" oninput={(changed) => (values[field.name] = encodeText(changed.currentTarget.value))}></textarea>
          {:else if field.options}
            <select bind:value={values[field.name]}>
              <option value="">Choose one</option>
              {#each field.options as option (option)}<option value={option}>{option}</option>{/each}
            </select>
          {:else if field.type === "string" && field.input === "multiline"}
            <textarea bind:value={values[field.name]}></textarea>
          {:else}
            <input bind:value={values[field.name]} inputmode={field.type === "string" ? undefined : "decimal"} />
          {/if}
          {#if field.description}<small class="help">{field.description}</small>{/if}
        </label>
      {/each}
    {/if}
    {#if fields || takesMessages}
      <label class="check"><input type="checkbox" bind:checked={asJson} onchange={() => { if (asJson) { asJson = false; try { json = JSON.stringify(currentInput(), null, 2); } catch { /* Keep the last valid text. */ } asJson = true; } }} /> <span>Edit inputs as JSON</span></label>
    {/if}
    {#if neededScope.kind === "resources"}
      <p class="help">Uses: {neededScope.resource_ids.map(resourceName).join(", ")}</p>
    {/if}
    {#if !permitted}
      <div class="missing" role="status">
        <span>{identity ? identity.display_name : "Routines"} may not use this yet. Without permission every run is refused.</span>
        <label>Permission
          <select bind:value={grantCondition}>
            <option value="requires-approval">{CONDITION_NAMES["requires-approval"]}</option>
            <option value="silent">{CONDITION_NAMES.silent}</option>
          </select>
        </label>
        <button type="button" onclick={() => void grant()}>Grant permission…</button>
      </div>
    {/if}
  {/if}

  <div class="two-col">
    <label>Repeat
      <select bind:value={repeat}>
        <option value="every">At an interval</option>
        <option value="daily">Every day</option>
        <option value="new-file">New files in a folder</option>
        <option value="cron">Cron schedule (advanced)</option>
        <option value="event">On an event (advanced)</option>
      </select>
    </label>
    {#if repeat === "every"}
      <div class="amount">
        <label>Every <input type="number" min="1" step="1" bind:value={everyCount} /></label>
        <label>Unit
          <select bind:value={everyUnit}>
            {#each TIME_UNITS as unit}<option value={unit.seconds}>{unit.name}s</option>{/each}
          </select>
        </label>
      </div>
    {:else if repeat === "daily"}
      <label>At (your time) <input type="time" bind:value={dailyAt} /></label>
    {:else if repeat === "cron"}
      <label>Five UTC fields <input bind:value={cron} placeholder="0 * * * *" /></label>
    {:else if repeat === "new-file"}
      <label>Folder
        <select bind:value={watched}>
          <option value="">Any watched folder</option>
          {#each resources.filter((resource) => resource.kind === "directory") as resource (resource.resource_id)}
            <option value={resource.resource_id}>{resource.display_name}</option>
          {/each}
        </select>
      </label>
    {:else}
      <label>Topic
        <select bind:value={topic}>
          {#each ROUTINE_EVENT_TOPICS as entry (entry)}<option value={entry}>{entry}</option>{/each}
        </select>
      </label>
    {/if}
  </div>
  {#if repeat === "daily"}<p class="help">Stored in UTC, so it moves by the clock change when your zone changes to or from summer time.</p>{/if}
  {#if repeat === "new-file"}<p class="help">Kestral only notices changes in folders that are watched (Settings, File resources).</p>{/if}
  {#if repeat === "event" && topic === RESOURCE_FILTER_TOPIC}
    <label>Resource reference (optional) <input bind:value={watched} /></label>
    <fieldset>
      <legend>Change kinds (none selected: any change, including deletions)</legend>
      <div class="kinds">
        {#each APP_DATA_CHANGE_KINDS as kind (kind)}
          <label class="check"><input type="checkbox" value={kind} bind:group={changeKinds} /> {kind}</label>
        {/each}
      </div>
    </fieldset>
  {/if}
  {#if preview?.next_at}<p class="help">First run: {localTime(preview.next_at)}</p>{/if}

  <fieldset>
    <legend>Notify me when it</legend>
    <div class="kinds">
      {#each NOTICE_EVENTS as [event, label] (event)}
        <label class="check"><input type="checkbox" value={event} bind:group={notifyEvents} /> {label}</label>
      {/each}
    </div>
    {#if notifyEvents.length}
      <label class="check"><input type="checkbox" bind:checked={notifyName} /> Show the routine's name</label>
      <p class="help">The message never contains inputs or results. Without the name it only says that a routine finished, did not finish or needs approval.</p>
      {#if !canNotify}<p class="help">No app can send them yet. Set one up under <strong>Notifications</strong>.</p>{/if}
    {/if}
  </fieldset>

  <details>
    <summary>Limits</summary>
    <div class="limits">
      <div class="amount">
        <label>Runs at most <input type="number" min="1" max="1000" step="1" bind:value={maxRuns} /></label>
        <label>per <input type="number" min="1" step="1" bind:value={windowCount} aria-label="Limit period length" /></label>
        <label>period unit
          <select bind:value={windowUnit}>
            {#each TIME_UNITS as unit}<option value={unit.seconds}>{unit.name}s</option>{/each}
          </select>
        </label>
      </div>
      <p class="help">When the limit is reached the routine pauses. It can resume once a slot is free.</p>
      <label>Runs at the same time <input type="number" min="1" max="8" step="1" bind:value={maxConcurrent} /></label>
      <label>Tool and model calls per run <input type="number" min="0" max="100" step="1" bind:value={maxChildren} /></label>
      <p class="help">An agent needs at least one call for its model. Permissions still decide what it may call.</p>
      <label>Pause after failures in a row <input type="number" min="1" max="100" step="1" bind:value={maxFailures} /></label>
      <div class="amount">
        <label>Wait for my approval <input type="number" min="1" step="1" bind:value={waitCount} /></label>
        <label>approval unit
          <select bind:value={waitUnit}>
            {#each TIME_UNITS.filter((unit) => unit.seconds <= 86400) as unit}<option value={unit.seconds}>{unit.name}s</option>{/each}
          </select>
        </label>
      </div>
    </div>
  </details>

  {#if formError}<p class="error" role="alert">{formError}</p>{/if}
  <div class="actions">
    <button class="primary" type="submit" disabled={saving}>
      {#if routine}{saving ? "Saving…" : "Save changes"}{:else}{saving ? "Creating…" : "Create routine"}{/if}
    </button>
    <button type="button" onclick={cancel} disabled={saving}>Cancel</button>
  </div>
</form>

<style>
  .card { background: var(--color-surface); border: 1px solid var(--color-border); border-radius: 0.9rem; padding: 1rem; }
  .form, .limits { display: grid; grid-template-columns: minmax(0, 1fr); gap: 0.85rem; }
  .limits { padding-top: 0.7rem; }
  h3, p { margin: 0; }
  label { display: grid; gap: 0.3rem; font-weight: 600; min-width: 0; }
  input, textarea, select { box-sizing: border-box; width: 100%; min-width: 0; border: 1px solid var(--color-border-strong); border-radius: 0.45rem; padding: 0.55rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; font-weight: 400; }
  .check { display: flex; flex-wrap: wrap; align-items: center; gap: 0.4rem; font-weight: 400; }
  .check input { width: auto; }
  fieldset { min-width: 0; margin: 0; border: 1px solid var(--color-border-strong); border-radius: 0.6rem; padding: 0.4rem 0.75rem 0.75rem; }
  legend { padding: 0 0.3rem; font-weight: 600; }
    .kinds, .actions { display: flex; flex-wrap: wrap; gap: 0.5rem 1rem; }
  .two-col, .amount { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 9rem), 1fr)); gap: 0.75rem; align-items: end; }
  .help { color: var(--color-text-muted); font-size: 0.88rem; font-weight: 400; }
  .missing { display: flex; flex-wrap: wrap; align-items: end; gap: 0.75rem; border: 1px solid var(--color-warning-border); border-radius: 0.6rem; padding: 0.75rem; background: var(--color-warning-soft); color: var(--color-warning-text); }
  .missing > span { flex: 1 1 100%; }
  button { border: 1px solid var(--color-border-strong); border-radius: 0.45rem; padding: 0.55rem 0.8rem; background: var(--color-surface-raised); color: var(--color-text); font: inherit; cursor: pointer; }
  button.primary { background: var(--color-accent); border-color: var(--color-accent); color: var(--color-accent-contrast); }
  .error { color: var(--color-danger-text); }
</style>
