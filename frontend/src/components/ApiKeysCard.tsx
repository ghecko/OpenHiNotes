import { useEffect, useState } from 'react';
import { Check, Copy, KeyRound, Loader, Plus, Trash2 } from 'lucide-react';
import { format, formatDistanceToNow } from 'date-fns';
import { apiKeysApi, AdminApiKey, ApiKey, CreatedApiKey } from '@/api/apiKeys';
import { parseServerDate } from '@/utils/dates';

const EXPIRY_CHOICES: { label: string; days: number | null }[] = [
  { label: 'Never expires', days: null },
  { label: 'Expires in 30 days', days: 30 },
  { label: 'Expires in 90 days', days: 90 },
  { label: 'Expires in 1 year', days: 365 },
];

function isExpired(key: ApiKey): boolean {
  return key.expires_at !== null && parseServerDate(key.expires_at).getTime() <= Date.now();
}

/** The scope that lets a key add recordings to the account (the meeting recorder of the desktop app). */
const SCOPE_RECORD = 'record';

/** "Adds recordings · Created Dec 3, 2026 · Last used 2 hours ago · Expires Mar 3, 2027" */
function describe(key: ApiKey): string {
  const parts = [`Created ${format(parseServerDate(key.created_at), 'PP')}`];
  if (key.scopes.includes(SCOPE_RECORD)) parts.unshift('Adds recordings');
  parts.push(
    key.last_used_at
      ? `Last used ${formatDistanceToNow(parseServerDate(key.last_used_at), { addSuffix: true })}`
      : 'Never used',
  );
  if (key.expires_at) {
    parts.push(`${isExpired(key) ? 'Expired' : 'Expires'} ${format(parseServerDate(key.expires_at), 'PP')}`);
  }
  return parts.join(' · ');
}

/**
 * The user's API keys: create one for an app outside the browser (the desktop
 * dictation app), see when each was last used, revoke one.
 *
 * `enabled` is the admin switch. When it is off the card stays visible only
 * if there are keys left, so they can still be revoked.
 */
export function ApiKeysCard({ enabled }: { enabled: boolean }) {
  const [keys, setKeys] = useState<ApiKey[] | null>(null);
  const [name, setName] = useState('');
  const [expiryDays, setExpiryDays] = useState<number | null>(null);
  // Off unless asked for: a key only writes to the account on purpose
  const [mayRecord, setMayRecord] = useState(false);
  const [creating, setCreating] = useState(false);
  // The key that was just created: the server never returns it again
  const [created, setCreated] = useState<CreatedApiKey | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    apiKeysApi
      .list()
      .then((list) => {
        if (!cancelled) setKeys(list);
      })
      .catch(() => {
        if (!cancelled) setKeys([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (keys === null || (!enabled && keys.length === 0)) return null;

  const create = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setCreating(true);
    setError(null);
    try {
      const key = await apiKeysApi.create(
        name.trim(),
        expiryDays,
        mayRecord ? ['transcribe', SCOPE_RECORD] : undefined,
      );
      setCreated(key);
      setCopied(false);
      setName('');
      setMayRecord(false);
      // Read the list again rather than keeping the key itself in it
      setKeys(await apiKeysApi.list());
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Could not create the key');
    } finally {
      setCreating(false);
    }
  };

  const copy = async () => {
    if (!created) return;
    try {
      await navigator.clipboard.writeText(created.key);
      setCopied(true);
    } catch {
      setError('Could not copy automatically: select the key and copy it');
    }
  };

  const revoke = async (key: ApiKey) => {
    if (!window.confirm(`Revoke "${key.name}"? The app that uses it stops working at once.`)) return;
    setError(null);
    try {
      await apiKeysApi.revoke(key.id);
      setKeys((list) => (list ?? []).filter((k) => k.id !== key.id));
      if (created?.id === key.id) setCreated(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Could not revoke the key');
    }
  };

  return (
    <div className="bg-white dark:bg-gray-800 rounded-lg p-6 border border-gray-200 dark:border-gray-700">
      <h2 className="text-lg font-bold text-gray-900 dark:text-white mb-1 flex items-center gap-2">
        <KeyRound className="w-5 h-5" />
        API keys
      </h2>
      <p className="text-xs text-gray-500 dark:text-gray-400 mb-4">
        A key lets an app outside the browser, such as the desktop dictation app, transcribe
        audio as you. It cannot read your transcriptions or change your account. A key
        created for it can also add recordings to your account (the app's meeting recorder).
      </p>

      {error && <p className="text-xs text-red-600 dark:text-red-400 mb-3">{error}</p>}

      {created && (
        <div className="mb-4 p-3 bg-green-50 dark:bg-green-900/20 border border-green-200/60 dark:border-green-800/40 rounded-lg">
          <p className="text-sm font-medium text-green-800 dark:text-green-200">
            Key "{created.name}" created. Copy it now: it will not be shown again.
          </p>
          <div className="mt-2 flex gap-2">
            <input
              readOnly
              value={created.key}
              onFocus={(e) => e.currentTarget.select()}
              aria-label="New API key"
              className="flex-1 min-w-0 px-3 py-2 font-mono text-xs bg-white dark:bg-gray-900 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded-lg"
            />
            <button
              type="button"
              onClick={copy}
              className="px-3 py-2 bg-green-600 hover:bg-green-700 text-white rounded-lg text-sm font-medium flex items-center gap-1.5 flex-shrink-0"
            >
              {copied ? <Check className="w-4 h-4" /> : <Copy className="w-4 h-4" />}
              {copied ? 'Copied' : 'Copy'}
            </button>
          </div>
          <button
            type="button"
            onClick={() => setCreated(null)}
            className="mt-2 text-xs text-green-700 dark:text-green-300 hover:underline"
          >
            I have saved it
          </button>
        </div>
      )}

      {keys.length > 0 && (
        <ul className="divide-y divide-gray-100 dark:divide-gray-700 mb-4">
          {keys.map((key) => (
            <li key={key.id} className="flex items-center gap-3 py-3">
              <KeyRound className={`w-4 h-4 flex-shrink-0 ${isExpired(key) ? 'text-amber-500' : 'text-gray-400'}`} />
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium text-gray-900 dark:text-white truncate">
                  {key.name}{' '}
                  <span className="font-mono text-xs font-normal text-gray-500 dark:text-gray-400">{key.prefix}…</span>
                </p>
                <p className="text-xs text-gray-500 dark:text-gray-400">{describe(key)}</p>
              </div>
              <button
                onClick={() => revoke(key)}
                title="Revoke"
                className="p-1.5 rounded text-red-600 hover:bg-red-50 dark:hover:bg-red-900/30"
              >
                <Trash2 className="w-4 h-4" />
              </button>
            </li>
          ))}
        </ul>
      )}

      {enabled ? (
        <form onSubmit={create} className="space-y-2">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            maxLength={60}
            disabled={creating}
            placeholder="Name of the new key, e.g. Home PC"
            aria-label="Name of the new key"
            className="w-full px-3 py-2 text-sm bg-white dark:bg-gray-700/50 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded-lg focus:outline-none focus:ring-2 focus:ring-primary-500/50 focus:border-primary-500 disabled:opacity-50"
          />
          <label className="flex items-start gap-2 text-xs text-gray-600 dark:text-gray-300">
            <input
              type="checkbox"
              checked={mayRecord}
              onChange={(e) => setMayRecord(e.target.checked)}
              disabled={creating}
              className="mt-0.5"
            />
            <span>
              May add recordings to my account (the meeting recorder of the desktop app). The key
              still cannot read, list or delete anything.
            </span>
          </label>
          <div className="flex gap-2">
            <select
              value={expiryDays ?? ''}
              onChange={(e) => setExpiryDays(e.target.value ? Number(e.target.value) : null)}
              disabled={creating}
              aria-label="Expiry of the new key"
              className="flex-1 min-w-0 px-3 py-2 text-sm bg-white dark:bg-gray-700/50 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded-lg disabled:opacity-50"
            >
              {EXPIRY_CHOICES.map((choice) => (
                <option key={choice.label} value={choice.days ?? ''}>
                  {choice.label}
                </option>
              ))}
            </select>
            <button
              type="submit"
              disabled={creating || !name.trim()}
              className="px-4 py-2 bg-primary-600 hover:bg-primary-700 text-white rounded-lg text-sm font-medium transition-colors disabled:opacity-50 flex items-center justify-center gap-2 flex-shrink-0"
            >
              {creating ? <Loader className="w-4 h-4 animate-spin" /> : <Plus className="w-4 h-4" />}
              Create key
            </button>
          </div>
        </form>
      ) : (
        <p className="text-xs text-amber-700 dark:text-amber-300">
          API keys are turned off by the administrator. These keys do not work until they are
          turned back on. You can still revoke them.
        </p>
      )}
    </div>
  );
}

/** Admin: every user's keys, each with a way to revoke it. */
export function AdminApiKeysList() {
  const [keys, setKeys] = useState<AdminApiKey[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    apiKeysApi
      .adminList()
      .then((list) => {
        if (!cancelled) setKeys(list);
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : 'Could not load the keys');
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const revoke = async (key: AdminApiKey) => {
    if (!window.confirm(`Revoke "${key.name}" of ${key.user_email}? The app that uses it stops working at once.`)) return;
    setError(null);
    try {
      await apiKeysApi.adminRevoke(key.id);
      setKeys((list) => (list ?? []).filter((k) => k.id !== key.id));
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Could not revoke the key');
    }
  };

  if (error && keys === null) return <p className="text-xs text-red-600 dark:text-red-400">{error}</p>;
  if (keys === null) return null;
  if (keys.length === 0) {
    return <p className="text-xs text-gray-500 dark:text-gray-400">No user has an API key.</p>;
  }

  return (
    <div>
      {error && <p className="text-xs text-red-600 dark:text-red-400 mb-2">{error}</p>}
      <ul className="divide-y divide-gray-100 dark:divide-gray-700">
        {keys.map((key) => (
          <li key={key.id} className="flex items-center gap-3 py-3">
            <KeyRound className={`w-4 h-4 flex-shrink-0 ${isExpired(key) ? 'text-amber-500' : 'text-gray-400'}`} />
            <div className="min-w-0 flex-1">
              <p className="text-sm font-medium text-gray-900 dark:text-white truncate">
                {key.user_display_name || key.user_email} · {key.name}{' '}
                <span className="font-mono text-xs font-normal text-gray-500 dark:text-gray-400">{key.prefix}…</span>
              </p>
              <p className="text-xs text-gray-500 dark:text-gray-400 truncate">
                {key.user_display_name ? `${key.user_email} · ` : ''}
                {describe(key)}
              </p>
            </div>
            <button
              onClick={() => revoke(key)}
              title="Revoke"
              className="p-1.5 rounded text-red-600 hover:bg-red-50 dark:hover:bg-red-900/30"
            >
              <Trash2 className="w-4 h-4" />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
