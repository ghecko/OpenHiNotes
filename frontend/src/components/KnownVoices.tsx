import { useCallback, useEffect, useState } from 'react';
import { Check, Loader, Pencil, Trash2, UserRound, X } from 'lucide-react';
import { voiceProfilesApi, VoicePerson } from '@/api/voiceProfiles';

/**
 * The people the user named in their meetings and asked to remember: who
 * they are, how many voice samples are kept, and a way to rename or forget
 * them. A voice gets here from a transcription (Edit Speaker Names, Remember this voice).
 */
export function KnownVoices() {
  const [people, setPeople] = useState<VoicePerson[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setPeople(await voiceProfilesApi.listPeople());
    } catch {
      setPeople([]);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const rename = async (person: VoicePerson) => {
    const wanted = name.trim();
    if (!wanted || wanted === person.name) {
      setEditing(null);
      return;
    }
    setBusy(person.id);
    setError(null);
    try {
      await voiceProfilesApi.renamePerson(person.id, wanted);
      setEditing(null);
      await load();
    } catch (e: any) {
      setError(e?.message || 'Could not rename this voice');
    } finally {
      setBusy(null);
    }
  };

  const forget = async (person: VoicePerson) => {
    const samples = person.samples === 1 ? '1 voice sample' : `${person.samples} voice samples`;
    if (!window.confirm(`Forget ${person.name}? This deletes ${samples}. Transcriptions keep the name where it is written.`)) return;
    setBusy(person.id);
    setError(null);
    try {
      await voiceProfilesApi.deletePerson(person.id);
      await load();
    } catch (e: any) {
      setError(e?.message || 'Could not forget this voice');
    } finally {
      setBusy(null);
    }
  };

  if (people === null) return null;

  return (
    <div className="space-y-2" data-testid="known-voices">
      <h3 className="text-sm font-semibold text-gray-900 dark:text-white">Known voices</h3>
      <p className="text-xs text-gray-500 dark:text-gray-400">
        People you named in a meeting and asked to remember. They need no account. Their voice is looked for in
        your own recordings only, and nobody else sees this list.
      </p>
      {error && <p className="text-xs text-red-600 dark:text-red-400">{error}</p>}
      {people.length === 0 ? (
        <p className="text-sm text-gray-500 dark:text-gray-400 py-1">
          None yet. In a transcript, open Edit Speaker Names and remember a speaker&apos;s voice under their name.
        </p>
      ) : (
        people.map((person) => (
          <div
            key={person.id}
            className="flex items-center justify-between gap-3 p-3 bg-gray-50 dark:bg-gray-700/50 rounded-lg"
          >
            <div className="flex items-center gap-3 min-w-0 flex-1">
              <UserRound className="w-5 h-5 text-violet-500 flex-shrink-0" />
              {editing === person.id ? (
                <input
                  autoFocus
                  value={name}
                  maxLength={120}
                  onChange={(e) => setName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') rename(person);
                    if (e.key === 'Escape') setEditing(null);
                  }}
                  className="flex-1 min-w-0 px-2 py-1 text-sm rounded bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 focus:outline-none focus:ring-2 focus:ring-violet-500"
                />
              ) : (
                <div className="min-w-0">
                  <p className="text-sm font-medium text-gray-900 dark:text-white truncate">{person.name}</p>
                  <p className="text-xs text-gray-500 dark:text-gray-400">
                    {person.samples === 1 ? '1 voice sample' : `${person.samples} voice samples`}
                  </p>
                </div>
              )}
            </div>
            <div className="flex items-center gap-1 flex-shrink-0">
              {busy === person.id ? (
                <Loader className="w-4 h-4 animate-spin text-gray-400" />
              ) : editing === person.id ? (
                <>
                  <button type="button" onClick={() => rename(person)} title="Save the name" className="p-2 text-violet-600 hover:bg-violet-100 dark:hover:bg-violet-900/30 rounded-lg">
                    <Check className="w-4 h-4" />
                  </button>
                  <button type="button" onClick={() => setEditing(null)} title="Cancel" className="p-2 text-gray-500 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg">
                    <X className="w-4 h-4" />
                  </button>
                </>
              ) : (
                <>
                  <button
                    type="button"
                    onClick={() => { setEditing(person.id); setName(person.name); setError(null); }}
                    title="Rename"
                    className="p-2 text-gray-500 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg"
                  >
                    <Pencil className="w-4 h-4" />
                  </button>
                  <button
                    type="button"
                    onClick={() => forget(person)}
                    title="Forget this voice"
                    className="p-2 text-red-500 hover:bg-red-100 dark:hover:bg-red-900/30 rounded-lg"
                  >
                    <Trash2 className="w-4 h-4" />
                  </button>
                </>
              )}
            </div>
          </div>
        ))
      )}
    </div>
  );
}
