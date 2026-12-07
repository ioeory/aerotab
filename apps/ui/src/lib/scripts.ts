import type { RpcClient } from './rpc';

export interface ScriptParam {
  name: string;
  label: string;
  default_value: string;
  required: boolean;
}

/** Local-only ordinary script definitions. Never copy SSH/auth objects here. */
export interface ScriptInput {
  id: string;
  name: string;
  command: string;
  description: string;
  profile_id: string | null;
  profile_ids: string[];
  use_sudo: boolean;
  params: ScriptParam[];
  default_args: string;
}

export interface SavedScript extends ScriptInput {
  version: number;
  updated_at: number;
}

export interface ScriptTargetSummary {
  profile_id: string;
  target: string;
}

export interface ScriptConfirmation {
  token: string;
  profile_id: string;
  target: string;
  targets?: ScriptTargetSummary[];
  script_name: string;
  command: string;
  timeout_seconds: number;
  output_limit: number;
  use_sudo?: boolean;
  multi?: boolean;
}

export type ScriptStatus = 'queued' | 'running' | 'completed' | 'cancelled' | 'timed_out' | 'output_limit' | 'failed';

export interface ScriptTask {
  id: string;
  script_id: string;
  script_name?: string;
  batch_id?: string | null;
  profile_id: string;
  target: string;
  status: ScriptStatus;
  stdout: string;
  stderr: string;
  exit_code: number | null;
  error: string | null;
  truncated: boolean;
}

export interface ScriptRunOptions {
  timeout_seconds?: number;
  use_sudo?: boolean;
  param_values?: Record<string, string>;
  args?: string;
}

export function normalizeProfileIds(profileId: string | null | undefined, profileIds?: readonly string[] | null): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of profileIds ?? []) {
    const id = raw?.trim();
    if (id && !seen.has(id)) {
      seen.add(id);
      out.push(id);
    }
  }
  if (!out.length && profileId?.trim()) {
    out.push(profileId.trim());
  }
  return out;
}

export function extractCommandPlaceholders(command: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  const re = /\{\{([A-Za-z_][A-Za-z0-9_]{0,63})\}\}/g;
  for (const match of command.matchAll(re)) {
    const name = match[1];
    if (name && !seen.has(name)) {
      seen.add(name);
      out.push(name);
    }
  }
  return out;
}

export function scriptPayload(draft: Partial<ScriptInput> & Pick<ScriptInput, 'id' | 'name' | 'command' | 'description'>): ScriptInput {
  const profile_ids = normalizeProfileIds(draft.profile_id, draft.profile_ids);
  return {
    id: draft.id,
    name: draft.name.trim(),
    command: draft.command,
    description: draft.description,
    profile_id: profile_ids[0] ?? null,
    profile_ids,
    use_sudo: !!draft.use_sudo,
    params: (draft.params ?? []).map(p => ({
      name: p.name.trim(),
      label: (p.label ?? '').trim(),
      default_value: p.default_value ?? '',
      required: !!p.required,
    })),
    default_args: draft.default_args ?? '',
  };
}

/** prepare never executes; only the explicit second action consumes a one-use token. */
export class ScriptRunner {
  confirmation: ScriptConfirmation | null = null;
  task: ScriptTask | null = null;
  tasks: ScriptTask[] = [];
  private generation = 0;
  constructor(private rpc: RpcClient) {}

  async prepare(id: string, target: string | string[], timeout_seconds = 30, options: ScriptRunOptions = {}) {
    const generation = ++this.generation;
    this.confirmation = null;
    const payload: Record<string, unknown> = {
      id,
      timeout_seconds: options.timeout_seconds ?? timeout_seconds,
    };
    if (Array.isArray(target)) payload.profile_ids = target;
    else payload.profile_id = target;
    if (options.use_sudo !== undefined) payload.use_sudo = options.use_sudo;
    if (options.param_values && Object.keys(options.param_values).length) payload.param_values = options.param_values;
    if (options.args !== undefined) payload.args = options.args;

    const result = await this.rpc.call<ScriptConfirmation>('scripts.prepare', payload);
    if (generation === this.generation) this.confirmation = result;
    return this.confirmation;
  }

  dismiss() {
    this.generation++;
    this.confirmation = null;
  }

  async confirm(sudo_password?: string): Promise<ScriptTask[]> {
    const confirmation = this.confirmation;
    if (!confirmation) throw new Error('Explicit target confirmation required');
    this.dismiss();
    const params: Record<string, unknown> = { token: confirmation.token };
    if (sudo_password) params.sudo_password = sudo_password;
    const result = await this.rpc.call<ScriptTask | { batch_id: string; tasks: ScriptTask[] }>('scripts.run', params);
    const created = 'tasks' in result && Array.isArray(result.tasks) ? result.tasks : [result as ScriptTask];
    this.tasks = created;
    this.task = created[0] ?? null;
    return created;
  }

  async refresh() {
    const previous = this.task;
    if (previous) {
      const result = await this.rpc.call<ScriptTask>('scripts.status', { id: previous.id });
      if (this.task === previous) this.task = result;
    }
    return this.task;
  }

  async cancel() {
    const previous = this.task;
    if (previous) {
      const result = await this.rpc.call<ScriptTask>('scripts.cancel', { id: previous.id });
      if (this.task?.id === previous.id) this.task = result;
    }
    return this.task;
  }

  async cancelBatch(batch_id: string) {
    return this.rpc.call<ScriptTask[]>('scripts.cancelBatch', { batch_id });
  }
}
