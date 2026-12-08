import { useState, useEffect } from 'react';
import { Layout } from '@/components/Layout';
import { settingsApi } from '@/api/settings';
import { voiceProfilesApi } from '@/api/voiceProfiles';
import { Server, Fingerprint, Users, KeyRound, CheckCircle, AlertCircle, Sparkles } from 'lucide-react';
import { AdminApiKeysList } from '@/components/ApiKeysCard';

export function FeatureSettings({ embedded }: { embedded?: boolean }) {
  const [message, setMessage] = useState<{ type: 'success' | 'error'; text: string } | null>(null);

  // Audio
  const [keepAudioEnabled, setKeepAudioEnabled] = useState(true);
  const [savingAudio, setSavingAudio] = useState(false);

  // Voice fingerprinting
  const [voiceFingerprintingEnabled, setVoiceFingerprintingEnabled] = useState(false);
  const [savingVoice, setSavingVoice] = useState(false);

  // Retention of per-transcription speaker embeddings
  const [retentionEnabled, setRetentionEnabled] = useState(false);
  const [savingRetention, setSavingRetention] = useState(false);
  const [retainedCount, setRetainedCount] = useState<number | null>(null);
  const [purging, setPurging] = useState(false);
  const [matchThreshold, setMatchThreshold] = useState('0.3');
  const [savingThreshold, setSavingThreshold] = useState(false);

  // Groups
  const [allowUserGroupCreation, setAllowUserGroupCreation] = useState(false);
  const [savingGroups, setSavingGroups] = useState(false);

  // API keys
  const [apiKeysEnabled, setApiKeysEnabled] = useState(false);
  const [savingApiKeys, setSavingApiKeys] = useState(false);

  // Review of transcripts by the LLM
  const [reviewEnabled, setReviewEnabled] = useState(false);
  const [savingReview, setSavingReview] = useState(false);

  useEffect(() => {
    loadAudio();
    loadVoiceFingerprinting();
    loadGroups();
  }, []);

  const loadAudio = async () => {
    try {
      const data = await settingsApi.getAudioSettings();
      setKeepAudioEnabled(data.keep_audio_enabled);
    } catch {
      // ignore
    }
  };

  const loadVoiceFingerprinting = async () => {
    try {
      const data = await settingsApi.getSettings();
      const setting = data.find((s) => s.key === 'voice_fingerprinting_enabled');
      setVoiceFingerprintingEnabled(setting?.value?.toLowerCase() === 'true');
      const retention = data.find((s) => s.key === 'speaker_embedding_retention_enabled');
      setRetentionEnabled(retention?.value?.toLowerCase() === 'true');
      const threshold = data.find((s) => s.key === 'speaker_match_threshold');
      if (threshold?.value) setMatchThreshold(String(threshold.value));
      const apiKeys = data.find((s) => s.key === 'api_keys_enabled');
      setApiKeysEnabled(apiKeys?.value?.toLowerCase() === 'true');
      const review = data.find((s) => s.key === 'transcript_review_enabled');
      setReviewEnabled(review?.value?.toLowerCase() === 'true');
    } catch {
      // ignore
    }
    try {
      const info = await voiceProfilesApi.adminCountTranscriptionEmbeddings();
      setRetainedCount(info.count);
    } catch {
      setRetainedCount(null);
    }
  };

  const handleToggleRetention = async () => {
    setSavingRetention(true);
    try {
      const newValue = !retentionEnabled;
      await settingsApi.updateSetting('speaker_embedding_retention_enabled', newValue ? 'true' : 'false');
      setRetentionEnabled(newValue);
      setMessage({
        type: 'success',
        text: `Speaker embedding retention ${newValue ? 'enabled' : 'disabled'}${
          !newValue && retainedCount ? ` (${retainedCount} already retained embeddings kept; purge below if needed)` : ''
        }`,
      });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update retention setting' });
    } finally {
      setSavingRetention(false);
    }
  };

  const handleSaveThreshold = async () => {
    const value = Number(matchThreshold);
    if (!Number.isFinite(value) || value < 0.05 || value > 0.9) {
      setMessage({ type: 'error', text: 'The voice match threshold is a number between 0.05 and 0.9' });
      return;
    }
    setSavingThreshold(true);
    try {
      await settingsApi.updateSetting('speaker_match_threshold', String(value));
      setMessage({ type: 'success', text: `Voice match threshold set to ${value}. It applies to the next transcriptions.` });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update the voice match threshold' });
    } finally {
      setSavingThreshold(false);
    }
  };

  const handlePurgeRetained = async () => {
    if (!window.confirm('Delete every retained per-transcription speaker embedding? Voice profiles are not affected. This cannot be undone.')) return;
    setPurging(true);
    try {
      const res = await voiceProfilesApi.adminPurgeTranscriptionEmbeddings();
      setRetainedCount(0);
      setMessage({ type: 'success', text: `${res.deleted} retained embedding(s) deleted` });
    } catch {
      setMessage({ type: 'error', text: 'Failed to purge retained embeddings' });
    } finally {
      setPurging(false);
    }
  };

  const loadGroups = async () => {
    try {
      const data = await settingsApi.getGroupsSettings();
      setAllowUserGroupCreation(data.allow_user_group_creation);
    } catch {
      // ignore
    }
  };

  const handleToggleKeepAudio = async () => {
    setSavingAudio(true);
    try {
      const newValue = !keepAudioEnabled;
      await settingsApi.updateAudioSettings(newValue);
      setKeepAudioEnabled(newValue);
      setMessage({ type: 'success', text: `Keep audio ${newValue ? 'enabled' : 'disabled'}` });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update audio setting' });
    } finally {
      setSavingAudio(false);
    }
  };

  const handleToggleVoiceFingerprinting = async () => {
    setSavingVoice(true);
    try {
      const newValue = !voiceFingerprintingEnabled;
      await settingsApi.updateSetting('voice_fingerprinting_enabled', newValue ? 'true' : 'false');
      setVoiceFingerprintingEnabled(newValue);
      setMessage({
        type: 'success',
        text: `Voice fingerprinting ${newValue ? 'enabled' : 'disabled'}`,
      });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update voice fingerprinting setting' });
    } finally {
      setSavingVoice(false);
    }
  };

  const handleToggleUserGroupCreation = async () => {
    setSavingGroups(true);
    try {
      const newValue = !allowUserGroupCreation;
      await settingsApi.updateGroupsSettings(newValue);
      setAllowUserGroupCreation(newValue);
      setMessage({
        type: 'success',
        text: `User group creation ${newValue ? 'enabled' : 'disabled'}`,
      });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update group creation setting' });
    } finally {
      setSavingGroups(false);
    }
  };

  const handleToggleReview = async () => {
    setSavingReview(true);
    try {
      const newValue = !reviewEnabled;
      await settingsApi.updateSetting('transcript_review_enabled', newValue ? 'true' : 'false');
      setReviewEnabled(newValue);
      setMessage({ type: 'success', text: `Review with AI ${newValue ? 'enabled' : 'disabled'}` });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update the review setting' });
    } finally {
      setSavingReview(false);
    }
  };

  const handleToggleApiKeys = async () => {
    setSavingApiKeys(true);
    try {
      const newValue = !apiKeysEnabled;
      await settingsApi.updateSetting('api_keys_enabled', newValue ? 'true' : 'false');
      setApiKeysEnabled(newValue);
      setMessage({
        type: 'success',
        text: `API keys ${newValue ? 'enabled' : 'disabled (existing keys are refused until you enable them again)'}`,
      });
    } catch {
      setMessage({ type: 'error', text: 'Failed to update API keys setting' });
    } finally {
      setSavingApiKeys(false);
    }
  };

  const Toggle = ({
    enabled,
    onClick,
    disabled,
  }: {
    enabled: boolean;
    onClick: () => void;
    disabled?: boolean;
  }) => (
    <button
      onClick={onClick}
      disabled={disabled}
      className={`relative inline-flex h-8 w-14 items-center rounded-full transition-colors flex-shrink-0 ml-4 ${
        enabled ? 'bg-blue-600' : 'bg-gray-300 dark:bg-gray-600'
      } ${disabled ? 'opacity-50' : ''}`}
    >
      <span
        className={`inline-block h-6 w-6 transform rounded-full bg-white transition-transform ${
          enabled ? 'translate-x-7' : 'translate-x-1'
        }`}
      />
    </button>
  );

  const content = (
    <div className="max-w-4xl mx-auto p-6 space-y-6">
      {/* Message banner */}
      {message && (
        <div
          className={`flex items-center gap-2 px-4 py-3 rounded-lg text-sm ${
            message.type === 'success'
              ? 'bg-green-50 dark:bg-green-900/20 text-green-700 dark:text-green-300 border border-green-200 dark:border-green-800'
              : 'bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-300 border border-red-200 dark:border-red-800'
          }`}
        >
          {message.type === 'success' ? (
            <CheckCircle className="w-4 h-4" />
          ) : (
            <AlertCircle className="w-4 h-4" />
          )}
          {message.text}
        </div>
      )}

      {/* Audio Storage */}
      <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-6">
        <div className="flex items-center gap-2 mb-4">
          <Server className="w-5 h-5 text-gray-500" />
          <h3 className="text-lg font-semibold text-gray-900 dark:text-white">Audio Storage</h3>
        </div>
        <div className="flex items-center justify-between">
          <div>
            <label className="text-sm font-medium text-gray-700 dark:text-gray-300">
              Allow users to keep audio
            </label>
            <p className="text-xs text-gray-500 dark:text-gray-400 mt-0.5">
              When enabled, users can choose to save audio files on the server alongside their
              transcriptions. When disabled, audio is always deleted after transcription completes.
            </p>
          </div>
          <Toggle enabled={keepAudioEnabled} onClick={handleToggleKeepAudio} disabled={savingAudio} />
        </div>
      </div>

      {/* Voice Fingerprinting */}
      <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-6">
        <div className="flex items-center gap-2 mb-4">
          <Fingerprint className="w-5 h-5 text-gray-500" />
          <h3 className="text-lg font-semibold text-gray-900 dark:text-white">Voice Fingerprinting</h3>
        </div>
        <div className="flex items-center justify-between">
          <div>
            <label className="text-sm font-medium text-gray-700 dark:text-gray-300">
              Enable voice fingerprinting
            </label>
            <p className="text-xs text-gray-500 dark:text-gray-400 mt-0.5">
              When enabled, users can record their voice to create a speaker profile. During
              transcription, speakers are automatically identified by matching against known
              profiles. Voice embeddings are encrypted at rest. Disabling this hides the feature
              from all users but does not delete existing profiles.
            </p>
          </div>
          <Toggle
            enabled={voiceFingerprintingEnabled}
            onClick={handleToggleVoiceFingerprinting}
            disabled={savingVoice}
          />
        </div>
        <div className="flex items-center justify-between mt-5 pt-5 border-t border-gray-200 dark:border-gray-700">
          <div>
            <label className="text-sm font-medium text-gray-700 dark:text-gray-300">
              Retain speaker embeddings from transcriptions
            </label>
            <p className="text-xs text-gray-500 dark:text-gray-400 mt-0.5">
              Keep the encrypted voice embedding of every diarized speaker together with its
              transcription. Users can then save a speaker as a voice profile from the transcript
              at any time, even after the audio was deleted, and confirmed identifications enrich
              profiles. Embeddings are deleted with their transcription. Without this, saving a
              voice from a transcript only works while the audio is still stored.
              {retainedCount !== null && (
                <span className="block mt-1 text-gray-600 dark:text-gray-300">
                  Currently retained: <strong>{retainedCount}</strong> embedding(s).
                  {retainedCount > 0 && (
                    <button
                      type="button"
                      onClick={handlePurgeRetained}
                      disabled={purging}
                      className="ml-2 text-red-600 dark:text-red-400 hover:underline disabled:opacity-50"
                    >
                      {purging ? 'Purging…' : 'Purge all'}
                    </button>
                  )}
                </span>
              )}
            </p>
          </div>
          <Toggle
            enabled={retentionEnabled}
            onClick={handleToggleRetention}
            disabled={savingRetention || !voiceFingerprintingEnabled}
          />
        </div>
        <div className="mt-5 pt-5 border-t border-gray-200 dark:border-gray-700 flex items-center justify-between gap-4">
          <div>
            <p className="text-sm font-medium text-gray-900 dark:text-white">Voice match threshold</p>
            <p className="text-sm text-gray-500 dark:text-gray-400 mt-1">
              How close a voice must be to a known one to be recognised: a distance between 0.05 and 0.9, 0.3 by
              default. Raise it when known voices are missed, lower it when strangers are given a name.
            </p>
          </div>
          <div className="flex items-center gap-2 flex-shrink-0">
            <input
              type="number"
              min={0.05}
              max={0.9}
              step={0.01}
              data-testid="match-threshold"
              value={matchThreshold}
              onChange={(e) => setMatchThreshold(e.target.value)}
              disabled={!voiceFingerprintingEnabled}
              className="w-20 px-2 py-1.5 text-sm rounded bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 disabled:opacity-50"
            />
            <button
              type="button"
              onClick={handleSaveThreshold}
              disabled={savingThreshold || !voiceFingerprintingEnabled}
              className="px-3 py-1.5 text-sm rounded bg-primary-600 hover:bg-primary-700 text-white disabled:opacity-50"
            >
              Save
            </button>
          </div>
        </div>
      </div>

      {/* Groups */}
      <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-6">
        <div className="flex items-center gap-2 mb-4">
          <Users className="w-5 h-5 text-gray-500" />
          <h3 className="text-lg font-semibold text-gray-900 dark:text-white">Groups</h3>
        </div>
        <div className="flex items-center justify-between">
          <div>
            <label className="text-sm font-medium text-gray-700 dark:text-gray-300">
              Allow users to create groups
            </label>
            <p className="text-xs text-gray-500 dark:text-gray-400 mt-0.5">
              When enabled, regular users can create their own groups and invite members. Admins
              can always create groups regardless of this setting.
            </p>
          </div>
          <Toggle
            enabled={allowUserGroupCreation}
            onClick={handleToggleUserGroupCreation}
            disabled={savingGroups}
          />
        </div>
      </div>

      {/* Review of transcripts by the LLM */}
      <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-6">
        <div className="flex items-center gap-2 mb-4">
          <Sparkles className="w-5 h-5 text-gray-500" />
          <h3 className="text-lg font-semibold text-gray-900 dark:text-white">Review with AI</h3>
        </div>
        <div className="flex items-center justify-between gap-6">
          <div>
            <label className="text-sm font-medium text-gray-700 dark:text-gray-300">
              Allow users to have transcripts reviewed by the language model
            </label>
            <p className="text-xs text-gray-500 dark:text-gray-400 mt-0.5">
              For transcription models that cannot be given a vocabulary. The language model reads a
              transcript and says where a vocabulary term was misheard; the server then puts the term
              back, and nothing else: the model never rewrites the text. Other words that look misheard
              are only suggested. Users ask for it per transcription (it is off by default in the
              transcription dialog) or from a transcript, and can undo every correction. Each review
              costs language model time.
            </p>
          </div>
          <Toggle enabled={reviewEnabled} onClick={handleToggleReview} disabled={savingReview} />
        </div>
      </div>

      {/* API keys */}
      <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-6">
        <div className="flex items-center gap-2 mb-4">
          <KeyRound className="w-5 h-5 text-gray-500" />
          <h3 className="text-lg font-semibold text-gray-900 dark:text-white">API Keys</h3>
        </div>
        <div className="flex items-center justify-between">
          <div>
            <label className="text-sm font-medium text-gray-700 dark:text-gray-300">
              Allow users to create API keys
            </label>
            <p className="text-xs text-gray-500 dark:text-gray-400 mt-0.5">
              When enabled, users can create keys in their settings for apps outside the browser,
              such as the desktop dictation app. A key can only send audio and get the text back:
              it cannot read transcriptions, change an account or reach admin pages. Disabling
              this refuses every existing key at once without deleting it.
            </p>
          </div>
          <Toggle enabled={apiKeysEnabled} onClick={handleToggleApiKeys} disabled={savingApiKeys} />
        </div>
        <div className="mt-5 pt-5 border-t border-gray-200 dark:border-gray-700">
          <label className="text-sm font-medium text-gray-700 dark:text-gray-300">Existing keys</label>
          <div className="mt-1">
            <AdminApiKeysList />
          </div>
        </div>
      </div>
    </div>
  );

  if (embedded) return content;
  return <Layout title="Feature Settings">{content}</Layout>;
}
