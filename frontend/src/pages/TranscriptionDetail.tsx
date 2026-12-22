import { useState, useEffect, useRef, useCallback, startTransition } from 'react';
import { useParams, useNavigate } from 'react-router-dom';
import { Layout } from '@/components/Layout';
import { TranscriptionViewer } from '@/components/TranscriptionViewer';
import { SpeakerEditor } from '@/components/SpeakerEditor';
import { SpeakerTimeline } from '@/components/SpeakerTimeline';
import { buildSpeakerColorMap, FALLBACK_COLOR } from '@/utils/speakerColors';
import { ChatPanel } from '@/components/ChatPanel';
import { transcriptionsApi } from '@/api/transcriptions';
import { summariesApi } from '@/api/summaries';
import { templatesApi } from '@/api/templates';
import { collectionsApi } from '@/api/collections';
import { settingsApi } from '@/api/settings';
import { useAppStore } from '@/store/useAppStore';
import { useDeviceConnection } from '@/hooks/useDeviceConnection';
import { findOnConnectedDevices, holderOf, useAudioLocator, useRecordingHolder } from '@/hooks/useDeviceFiles';
import { deviceManager, deviceService } from '@/services/deviceService';
import { playableAudio } from '@/utils/playableAudio';
import {
  Transcription, Summary, SummaryTemplate, Collection, VoiceSources,
  LlmFeatures, ReasoningLevel, ACTIVE_SUMMARY_STATUSES,
} from '@/types';
import { useAuthStore } from '@/store/useAuthStore';
import { format } from 'date-fns';
import { Save, Loader, Plus, Pencil, Trash2, X, FileText, Maximize2, Download, Play, Pause, Volume2, Disc3, Share2, Lock, Eye, ChevronDown, Pin, CloudUpload } from 'lucide-react';
import { ShareModal } from '@/components/ShareModal';
import { InteractiveMarkdown } from '@/components/InteractiveMarkdown';
import { CopyMarkdownButton } from '@/components/CopyMarkdownButton';
import { AddToVocabularyModal } from '@/components/AddToVocabularyModal';
import { TranscriptReviewPanel } from '@/components/TranscriptReviewPanel';
import { UntranscribedNotice } from '@/components/UntranscribedNotice';
import { useMonoPlayback } from '@/utils/monoPlayback';
import { CollectionBadge, knownCollections } from '@/components/CollectionBadge';
import { TemplateSelector } from '@/components/TemplateSelector';
import { CustomPromptModal } from '@/components/CustomPromptModal';
import { ReasoningSelect } from '@/components/ReasoningSelect';
import { SummaryJobCard } from '@/components/SummaryJobCard';
import { SummaryMeta } from '@/components/SummaryReasoning';
import { formatMarkdown } from '@/utils/formatMarkdown';
import { parseServerDate } from '@/utils/dates';

function SummaryModal({
  summary,
  onClose,
  onDelete,
  onContentChange,
  onExportMarkdown,
  onExportPDF,
}: {
  summary: Summary;
  onClose: () => void;
  onDelete: (id: string) => void;
  onContentChange?: (newContent: string) => void;
  onExportMarkdown: (summary: Summary) => void;
  onExportPDF: (summary: Summary) => void;
}) {
  const [showExport, setShowExport] = useState(false);
  const exportRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const handleOutsideClick = (e: MouseEvent) => {
      if (exportRef.current && !exportRef.current.contains(e.target as Node)) {
        setShowExport(false);
      }
    };
    document.addEventListener('mousedown', handleOutsideClick);
    return () => document.removeEventListener('mousedown', handleOutsideClick);
  }, []);

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50" onClick={onClose}>
      <div
        className="bg-white dark:bg-gray-800 rounded-xl shadow-2xl w-full max-w-3xl max-h-[80vh] flex flex-col mx-4"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between px-6 py-4 border-b border-gray-200 dark:border-gray-700">
          <div>
            <p className="text-sm font-semibold text-gray-900 dark:text-white">Summary</p>
            <p className="text-xs text-gray-500 dark:text-gray-400">
              {format(parseServerDate(summary.created_at), 'MMM d, yyyy HH:mm')} &bull; {summary.model_used}
            </p>
          </div>
          <div className="flex items-center gap-2">
            <CopyMarkdownButton
              content={summary.content}
              label="Copy"
              className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-gray-700 dark:text-gray-300 bg-gray-100 dark:bg-gray-700 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg transition-colors"
            />
            <div className="relative" ref={exportRef}>
              <button
                onClick={() => setShowExport((v) => !v)}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-gray-700 dark:text-gray-300 bg-gray-100 dark:bg-gray-700 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg transition-colors"
              >
                <Download className="w-3.5 h-3.5" />
                Export
                <ChevronDown className="w-3 h-3" />
              </button>
              {showExport && (
                <div className="absolute right-0 mt-1 w-36 bg-white dark:bg-gray-800 border border-gray-200 dark:border-gray-700 rounded-lg shadow-lg z-20 overflow-hidden">
                  <button
                    onClick={() => { setShowExport(false); onExportMarkdown(summary); }}
                    className="w-full text-left px-3 py-2 text-xs text-gray-700 dark:text-gray-300 hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors"
                  >
                    Markdown (.md)
                  </button>
                  <button
                    onClick={() => { setShowExport(false); onExportPDF(summary); }}
                    className="w-full text-left px-3 py-2 text-xs text-gray-700 dark:text-gray-300 hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors"
                  >
                    PDF Document (.pdf)
                  </button>
                </div>
              )}
            </div>

            <button
              onClick={() => onDelete(summary.id)}
              className="p-2 text-gray-400 hover:text-red-500 hover:bg-red-50 dark:hover:bg-red-900/20 rounded-lg transition-colors"
              title="Delete summary"
            >
              <Trash2 className="w-4 h-4" />
            </button>
            <button
              onClick={onClose}
              className="p-2 text-gray-400 hover:text-gray-700 dark:hover:text-gray-200 hover:bg-gray-100 dark:hover:bg-gray-700 rounded-lg transition-colors"
            >
              <X className="w-5 h-5" />
            </button>
          </div>
        </div>
        {/* Body */}
        <div className="flex-1 overflow-y-auto px-6 py-4">
          <SummaryMeta summary={summary} />
          <InteractiveMarkdown
            content={summary.content}
            onContentChange={onContentChange}
            className="text-sm text-gray-700 dark:text-gray-300 leading-relaxed markdown-content"
          />
        </div>
      </div>
    </div>
  );
}

export function TranscriptionDetail() {
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();

  const [transcription, setTranscription] = useState<Transcription | null>(null);
  const [summaries, setSummaries] = useState<Summary[]>([]);
  const [templates, setTemplates] = useState<SummaryTemplate[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [isSavingNotes, setIsSavingNotes] = useState(false);
  const [notes, setNotes] = useState('');
  const [showSpeakerEditor, setShowSpeakerEditor] = useState(false);
  const [matchError, setMatchError] = useState<string | null>(null);
  const [voiceSources, setVoiceSources] = useState<VoiceSources | null>(null);
  const authUser = useAuthStore((s) => s.user);
  const [timelineHover, setTimelineHover] = useState<string | null>(null);
  const [showCustomPrompt, setShowCustomPrompt] = useState(false);
  const [summaryError, setSummaryError] = useState<string | null>(null);
  const [selectedTemplate, setSelectedTemplate] = useState<string>('');
  const [isGeneratingSummary, setIsGeneratingSummary] = useState(false);
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [editTitle, setEditTitle] = useState('');
  const titleInputRef = useRef<HTMLInputElement>(null);
  const [openSummaryId, setOpenSummaryId] = useState<string | null>(null);
  const [showAllTemplates, setShowAllTemplates] = useState(false);

  // Thinking level for the next summary, and what the LLM supports
  const [llmFeatures, setLlmFeatures] = useState<LlmFeatures | null>(null);
  const [reasoningLevel, setReasoningLevel] = useState<ReasoningLevel>('default');

  // Collection assignment
  const [collections, setCollections] = useState<Collection[]>([]);
  const [vocabularyDraft, setVocabularyDraft] = useState<{ heardAs: string; term: string } | null>(null);

  // Share modal
  const [showShareModal, setShowShareModal] = useState(false);

  // Export dropdown
  const [showExportMenu, setShowExportMenu] = useState(false);
  const exportMenuRef = useRef<HTMLDivElement>(null);
  const [activeExportSummaryId, setActiveExportSummaryId] = useState<string | null>(null);
  const inlineExportRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const handler = (e: MouseEvent) => {
      if (exportMenuRef.current && !exportMenuRef.current.contains(e.target as Node)) {
        setShowExportMenu(false);
      }
      if (inlineExportRef.current && !inlineExportRef.current.contains(e.target as Node)) {
        setActiveExportSummaryId(null);
      }
    };
    document.addEventListener('mousedown', handler);
    return () => document.removeEventListener('mousedown', handler);
  }, []);

  // Whether the admin allows the review by the LLM
  const [reviewEnabled, setReviewEnabled] = useState(false);
  useEffect(() => {
    settingsApi.getFeatureFlags()
      .then((flags) => setReviewEnabled(flags.transcript_review_enabled === true))
      .catch(() => { /* the panel stays hidden */ });
  }, []);

  // Follow a review while it runs: its corrections land in the transcript as it goes
  const reviewRunning = transcription?.review_status === 'pending' || transcription?.review_status === 'running';
  useEffect(() => {
    if (!reviewRunning || !transcription?.id) return;
    const tid = transcription.id;
    let cancelled = false;
    const timer = setInterval(async () => {
      try {
        const t = await transcriptionsApi.getTranscription(tid);
        if (cancelled) return;
        setTranscription(t);
        if (t.review_status !== 'pending' && t.review_status !== 'running') {
          // The automatic summary waited for the review
          setSummaries(await summariesApi.getSummaries(tid));
        }
      } catch {
        // transient, next tick retries
      }
    }, 2000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [reviewRunning, transcription?.id]);

  /** Bring a passage of the transcript into view and flash it. */
  const showSegment = (index: number) => {
    const el = document.querySelector<HTMLElement>(`[data-segment-index="${index}"]`);
    if (!el) return;
    el.scrollIntoView({ block: 'center', behavior: 'smooth' });
    el.classList.add('ring-2', 'ring-amber-400');
    window.setTimeout(() => el.classList.remove('ring-2', 'ring-amber-400'), 1800);
  };

  // Derived permission
  const permissionLevel = transcription?.permission_level || 'owner';
  const canEdit = permissionLevel === 'owner' || permissionLevel === 'write';
  const isWhisper = transcription?.recording_type === 'whisper';
  const isOwner = permissionLevel === 'owner';

  // Phase 6 follow-up — delete from the detail page.
  const handleDeleteTranscription = useCallback(async () => {
    if (!transcription) return;
    const name = transcription.title || transcription.original_filename;
    if (!window.confirm(`Delete "${name}"? This cannot be undone.`)) return;
    try {
      await transcriptionsApi.deleteTranscription(transcription.id);
      navigate('/transcriptions');
    } catch (err) {
      console.error('Failed to delete transcription:', err);
      alert(`Could not delete: ${err instanceof Error ? err.message : 'unknown error'}`);
    }
  }, [transcription, navigate]);

  // Audio playback
  const recordings = useAppStore((s) => s.recordings);
  const { downloadRecording, device } = useDeviceConnection();
  const connectedIds = useAppStore((s) => s.devices.map((d) => d.id).join(','));
  const { locate: locateSource } = useAudioLocator();
  const audioRef = useRef<HTMLAudioElement>(null);
  const [audioBlob, setAudioBlob] = useState<Blob | null>(null);
  const [audioSrc, setAudioSrc] = useState<string>('');
  useMonoPlayback(audioRef, audioSrc, transcription?.source_kind === 'desktop');
  const [isLoadingAudio, setIsLoadingAudio] = useState(false);
  const [loadAudioProgress, setLoadAudioProgress] = useState(0);
  const [isPlaying, setIsPlaying] = useState(false);
  // Why the browser stopped playing, when it did
  const [audioError, setAudioError] = useState<string | null>(null);
  const [playbackTime, setPlaybackTime] = useState(0);
  const [audioDuration, setAudioDuration] = useState(0);
  const [volume, setVolume] = useState(1);
  // Where the audio of this transcription is reachable from:
  //   1. the server keeps it (audio_available + keep_audio): no device is
  //      asked, the auto-load effect below fetches it;
  //   2. a combined transcription: the merged file only ever lived on the
  //      server, so no device has a counterpart (asking would always answer
  //      'not_found' and look like an orphan);
  //   3. otherwise the connected HiDocks, all of them and not only the one
  //      shown. The answer follows what happens while the page is open: a
  //      device plugged in or out, another one shown, a list read.
  const deviceFileName =
    transcription?.original_filename
    && !(transcription.audio_available && transcription.keep_audio)
    && !(transcription.combined_sources && transcription.combined_sources.length > 0)
    && device?.connected
      ? transcription.original_filename
      : null;
  const { holder: audioHolder, state: deviceLookupState, unreadable: unreadDevices } = useRecordingHolder(deviceFileName);
  // "Save audio on server" (re-attach audio after a keep_audio=off transcription)
  const [keepAudioEnabled, setKeepAudioEnabled] = useState(true);
  const [isSavingAudio, setIsSavingAudio] = useState(false);
  const [saveAudioProgress, setSaveAudioProgress] = useState(0);
  const [saveAudioError, setSaveAudioError] = useState<string | null>(null);

  // Admin switch: when keeping audio is disabled, hide "Save on server".
  useEffect(() => {
    settingsApi.getAudioSettings()
      .then((s) => setKeepAudioEnabled(s.keep_audio_enabled))
      .catch(() => { /* keep default */ });
    settingsApi.getLlmFeatures()
      .then(setLlmFeatures)
      .catch(() => { /* no selector */ });
  }, []);

  // Subscribe to real-time updates when transcription is queued/processing
  useEffect(() => {
    if (!transcription) return;
    if (transcription.status !== 'queued' && transcription.status !== 'processing') return;

    const abort = transcriptionsApi.streamQueueStatus(
      transcription.id,
      (event) => {
        // Handle terminal events outside the state updater (side-effects
        // should not live inside setState callbacks).
        if (event.event === 'completed' || event.event === 'failed' || event.event === 'cancelled') {
          setTranscription((prev) => {
            if (!prev) return prev;
            return {
              ...prev,
              status: event.status as Transcription['status'],
              progress: event.event === 'completed' ? 100 : prev.progress,
              queue_position: null,
            };
          });
          // Reload full data shortly after — transcript & speakers (and the
          // pending auto-summary, if any) are committed before the SSE event.
          setTimeout(() => loadData(), 600);
          return;
        }

        // Progress / position updates — never set status to "completed"
        // from a progress event (defense-in-depth against backend race).
        setTranscription((prev) => {
          if (!prev) return prev;
          const updates: Partial<Transcription> = {};
          if (event.progress != null) updates.progress = event.progress;
          if (event.stage !== undefined) updates.progress_stage = event.stage ?? null;
          if (event.queue_position != null) updates.queue_position = event.queue_position;
          if (event.status && event.status !== 'completed' && event.status !== 'failed') {
            updates.status = event.status as Transcription['status'];
          }
          return { ...prev, ...updates };
        });
      },
      (err) => console.error('Queue stream error:', err),
    );

    return () => abort();
  }, [transcription?.id, transcription?.status]);

  useEffect(() => {
    loadData();
  }, [id]);

  const loadData = async () => {
    if (!id) return;

    setIsLoading(true);
    try {
      const t = await transcriptionsApi.getTranscription(id);
      setTranscription(t);
      setNotes(t.notes || '');

      const s = await summariesApi.getSummaries(id);
      setSummaries(s);

      const recType = t.recording_type === 'whisper' ? 'whisper' : 'record';
      const temps = await templatesApi.getTemplates({ targetType: showAllTemplates ? undefined : recType });
      setTemplates(temps);

      const colls = await collectionsApi.list();
      setCollections(colls);
      if (temps.length > 0) {
        setSelectedTemplate(temps[0].id);
      }
    } catch (error) {
      console.error('Failed to load transcription:', error);
    } finally {
      setIsLoading(false);
    }
  };

  // Poll while a summary is queued or being generated (background LLM queue).
  const hasActiveSummary = summaries.some((s) => ACTIVE_SUMMARY_STATUSES.includes(s.status));
  useEffect(() => {
    if (!hasActiveSummary || !transcription?.id) return;
    const tid = transcription.id;
    let cancelled = false;
    const timer = setInterval(async () => {
      try {
        const s = await summariesApi.getSummaries(tid);
        if (!cancelled) setSummaries(s);
      } catch {
        // transient, next tick retries
      }
    }, 2000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [hasActiveSummary, transcription?.id]);

  // Reload templates when showAllTemplates toggle changes
  useEffect(() => {
    if (!transcription) return;
    const recType = transcription.recording_type === 'whisper' ? 'whisper' : 'record';
    templatesApi.getTemplates({ targetType: showAllTemplates ? undefined : recType }).then((temps) => {
      setTemplates(temps);
      if (temps.length > 0 && !temps.find((t) => t.id === selectedTemplate)) {
        setSelectedTemplate(temps[0].id);
      }
    });
  }, [showAllTemplates]);

  const handleAddToCollection = async (collectionId: string) => {
    if (!transcription || !collectionId) return;
    try {
      await collectionsApi.assignTranscription(collectionId, transcription.id);
      setTranscription({ ...transcription, collection_ids: [...transcription.collection_ids, collectionId] });
    } catch (err: any) {
      alert(err?.message || 'Could not add to the collection');
    }
  };

  const handleRemoveFromCollection = async (collectionId: string) => {
    if (!transcription) return;
    try {
      await collectionsApi.removeTranscription(collectionId, transcription.id);
      setTranscription({ ...transcription, collection_ids: transcription.collection_ids.filter((c) => c !== collectionId) });
    } catch (err: any) {
      alert(err?.message || 'Could not remove from the collection');
    }
  };

  const handleStartEditTitle = () => {
    if (!transcription) return;
    setEditTitle(transcription.title || transcription.original_filename);
    setIsEditingTitle(true);
    setTimeout(() => titleInputRef.current?.focus(), 0);
  };

  const handleSaveTitle = async () => {
    if (!transcription) return;
    const trimmed = editTitle.trim();
    const newTitle = !trimmed || trimmed === transcription.original_filename ? null : trimmed;
    setIsEditingTitle(false);
    if (newTitle !== transcription.title) {
      try {
        const updated = await transcriptionsApi.updateTitle(transcription.id, newTitle);
        setTranscription(updated);
      } catch (error) {
        console.error('Failed to update title:', error);
      }
    }
  };

  const handleCancelEditTitle = () => {
    setIsEditingTitle(false);
  };

  const handleTitleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      handleSaveTitle();
    } else if (e.key === 'Escape') {
      handleCancelEditTitle();
    }
  };

  const handleSaveNotes = async () => {
    if (!transcription) return;

    setIsSavingNotes(true);
    try {
      const updated = await transcriptionsApi.updateNotes(transcription.id, notes);
      setTranscription(updated);
    } catch (error) {
      console.error('Failed to save notes:', error);
    } finally {
      setIsSavingNotes(false);
    }
  };

  const handleSaveSpeakers = async (speakers: Record<string, string>) => {
    if (!transcription) return;

    try {
      const updated = await transcriptionsApi.updateSpeakers(transcription.id, speakers);
      setTranscription(updated);
      setShowSpeakerEditor(false);
    } catch (error) {
      console.error('Failed to save speakers:', error);
    }
  };

  const handleMergeSpeakers = async (source: string, target: string) => {
    if (!transcription) return;
    try {
      const updated = await transcriptionsApi.mergeSpeakers(transcription.id, source, target);
      setTranscription(updated);
    } catch (error) {
      console.error('Failed to merge speakers:', error);
    }
  };

  const handleMatchDecision = async (label: string, action: 'confirm' | 'reject', enroll: boolean) => {
    if (!transcription) return;
    setMatchError(null);
    try {
      const updated = await transcriptionsApi.decideSpeakerMatch(transcription.id, label, action, enroll);
      setTranscription(updated);
    } catch (error: any) {
      console.error('Failed to record speaker match decision:', error);
      setMatchError(error?.message || 'Could not save the decision');
      // The verdict itself may have been saved even if enrolment failed: refresh.
      try { setTranscription(await transcriptionsApi.getTranscription(transcription.id)); } catch { /* ignore */ }
    }
  };

  const loadVoiceSources = useCallback(async (id: string) => {
    try {
      setVoiceSources(await transcriptionsApi.getVoiceSources(id));
    } catch {
      setVoiceSources(null);
    }
  }, []);

  useEffect(() => {
    if (transcription?.status === 'completed' && transcription.recording_type !== 'whisper' && showSpeakerEditor) {
      loadVoiceSources(transcription.id);
    }
  }, [transcription?.id, transcription?.status, transcription?.recording_type, showSpeakerEditor, loadVoiceSources]);

  const handleEnrollSpeaker = async (
    speakerLabel: string, userId: string | null, profileLabel: string, personName?: string,
  ) => {
    if (!transcription) return;
    await transcriptionsApi.enrollSpeaker(transcription.id, speakerLabel, { userId, personName, label: profileLabel });
    setTranscription(await transcriptionsApi.getTranscription(transcription.id));
    await loadVoiceSources(transcription.id);
  };

  const handleSplitSegment = async (segmentIndex: number, wordIndex: number, newSpeaker?: string, newSpeakerName?: string) => {
    if (!transcription) return;
    try {
      const updated = await transcriptionsApi.splitSegment(transcription.id, segmentIndex, wordIndex, newSpeaker, newSpeakerName);
      setTranscription(updated);
    } catch (error) {
      console.error('Failed to split segment:', error);
    }
  };

  const speakerColorMap = buildSpeakerColorMap(transcription?.segments || []);
  const colorForSpeaker = (spk: string | undefined) =>
    (spk && speakerColorMap.get(spk)) || FALLBACK_COLOR;

  /** Queue a summary from a template or a custom prompt. Throws on failure. */
  const runSummary = async (opts: { templateId?: string; customPrompt?: string }) => {
    if (!transcription) return;
    setIsGeneratingSummary(true);
    setSummaryError(null);
    try {
      const summary = await summariesApi.createSummary({
        transcription_id: transcription.id,
        template_id: opts.templateId,
        custom_prompt: opts.customPrompt,
        reasoning_level: reasoningLevel,
      });
      setSummaries((prev) => [...prev, summary]);
    } finally {
      setIsGeneratingSummary(false);
    }
  };

  const replaceSummary = (updated: Summary) =>
    setSummaries((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));

  const handleCancelSummary = async (id: string) => {
    try {
      replaceSummary(await summariesApi.cancelSummary(id));
    } catch (error) {
      setSummaryError(error instanceof Error ? error.message : 'Failed to cancel summary');
    }
  };

  const handleRetrySummary = async (id: string) => {
    try {
      replaceSummary(await summariesApi.retrySummary(id));
    } catch (error) {
      setSummaryError(error instanceof Error ? error.message : 'Failed to retry summary');
    }
  };

  const handleGenerateSummary = async () => {
    try {
      await runSummary({ templateId: selectedTemplate });
    } catch (error) {
      console.error('Failed to generate summary:', error);
      setSummaryError(error instanceof Error ? error.message : 'Failed to generate summary');
    }
  };

  /** After a template is created/updated from the custom prompt modal. */
  const handleTemplateSaved = async (saved: SummaryTemplate) => {
    if (!transcription) return;
    const recType = transcription.recording_type === 'whisper' ? 'whisper' : 'record';
    try {
      const temps = await templatesApi.getTemplates({ targetType: showAllTemplates ? undefined : recType });
      setTemplates(temps);
      if (temps.find((t) => t.id === saved.id)) setSelectedTemplate(saved.id);
    } catch (error) {
      console.error('Failed to reload templates:', error);
    }
  };

  // --- Audio playback ---
  // Find the matching device recording for this transcription
  const sourceRecording = transcription
    ? recordings.find((r) => r.fileName === transcription.original_filename)
      ?? (audioHolder?.recording.fileName === transcription.original_filename ? audioHolder.recording : undefined)
    : undefined;

  // Combined transcriptions are merged from several recordings and have no
  // single counterpart on the device — audio, if any, lives only on the server.
  const combinedSources = transcription?.combined_sources ?? [];
  const isCombined = combinedSources.length > 0;
  // With several HiDocks, "not on the connected device" has three meanings
  const sourceLocation = transcription ? locateSource(transcription) : null;
  // Uploaded or recorded in the browser: no device ever held this audio
  const noDeviceCopyMessage =
    sourceLocation?.kind === 'upload'
      ? 'This audio was uploaded and was not kept on the server'
      : sourceLocation?.kind === 'recording'
        ? 'This audio was recorded in the browser and was not kept on the server'
        : sourceLocation?.kind === 'desktop'
          ? 'This meeting was recorded by the desktop app and its audio was not kept on the server'
          : null;
  // A connected HiDock that does not give its file list: the recording may be on it
  const unreadLabels = useAppStore.getState().devices
    .filter((d) => unreadDevices.includes(d.id))
    .map((d) => d.name);
  const sourceNotFoundMessage = noDeviceCopyMessage ??
    (unreadLabels.length > 0
      ? `The file list of ${unreadLabels.join(' and ')} could not be read: the recording may be on it`
      : sourceLocation?.kind === 'other_device'
      ? `Source recording is on ${sourceLocation.device}. Connect that device to load the audio`
      : sourceLocation?.kind === 'orphan' && sourceLocation.device
        ? `Source recording is no longer on ${sourceLocation.device}`
        : connectedIds.includes(',')
          ? 'Source recording not found on the connected devices'
          : 'Source recording not found on device');

  // Seed audioDuration from server-side transcription metadata as soon as
  // transcription is loaded. This is the load-bearing fallback for audio
  // duration display — it doesn't depend on the <audio> element existing,
  // on loadedmetadata firing, or on the seek-to-EOF hack succeeding. The
  // audio events effect below may still refine this value with a more
  // precise client-side duration if the browser delivers one.
  useEffect(() => {
    if (transcription?.audio_duration && transcription.audio_duration > 0) {
      setAudioDuration(transcription.audio_duration);
    }
  }, [transcription?.audio_duration]);

  // Check blob cache on mount / when recording is found
  useEffect(() => {
    if (!transcription) return;
    const holder = audioHolder && deviceManager.service(audioHolder.deviceId);
    const cached = (holder || deviceService).getCachedBlob(transcription.original_filename);
    if (cached) setAudioBlob(cached);
  }, [transcription?.original_filename, audioHolder]);

  // Create / revoke object URL from blob
  useEffect(() => {
    setAudioError(null);
    setIsPlaying(false);
    if (!audioBlob) { setAudioSrc(''); return; }
    // The element gets a version every browser decodes (the MP3 of an H1 is
    // rewritten); saving and downloading keep the blob as it came.
    let url = '';
    let cancelled = false;
    playableAudio(audioBlob).then((playable) => {
      if (cancelled) return;
      url = URL.createObjectURL(playable);
      setAudioSrc(url);
    });
    return () => {
      cancelled = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [audioBlob]);


  const handleLoadAudioFromServer = useCallback(async () => {
    if (!transcription || !transcription.audio_available) return;
    setIsLoadingAudio(true);
    setLoadAudioProgress(0);
    try {
      const blobUrl = await transcriptionsApi.getAudioBlobUrl(transcription.id);
      // Fetch as blob for the audio element
      const resp = await fetch(blobUrl);
      const blob = await resp.blob();
      setAudioBlob(blob);
      setLoadAudioProgress(100);
    } catch (err) {
      console.error('Failed to load audio from server:', err);
    } finally {
      setIsLoadingAudio(false);
    }
  }, [transcription]);

  // Pull the source recording from the HiDock (blob cache first). Shared by
  // "Load from Device" and "Save on server". Returns null when the recording
  // is not on the device or the transfer failed (already logged).
  const fetchDeviceBlob = useCallback(async (
    onProgress: (pct: number) => void,
  ): Promise<Blob | null> => {
    if (!transcription) return null;
    // The recording is on one of the connected HiDocks: the one the lookup
    // found, or whichever has it now (lists not read yet are read first)
    let holder = holderOf(transcription.original_filename) ?? audioHolder;
    if (!holder) {
      try {
        holder = await findOnConnectedDevices(transcription.original_filename);
      } catch (e) {
        console.warn('[OpenHiNotes] Could not refresh recording list:', e);
      }
    }
    const service = (holder && deviceManager.service(holder.deviceId)) || deviceService;
    const cached = service.getCachedBlob(transcription.original_filename);
    if (cached) return cached;

    const rec = holder?.recording;
    if (!rec) {
      console.error('[OpenHiNotes] Recording not found on device:', transcription.original_filename);
      return null;
    }
    const blob = await downloadRecording(
      rec.fileName,
      rec.size,
      (pct) => onProgress(Math.round(pct)),
      rec.fileVersion,
      holder?.deviceId,
    );
    if (blob) service.setCachedBlob(rec.fileName, blob);
    return blob ?? null;
  }, [audioHolder, transcription, downloadRecording]);

  const handleLoadAudio = useCallback(async () => {
    if (!transcription) return;
    setIsLoadingAudio(true);
    setLoadAudioProgress(0);
    try {
      const blob = await fetchDeviceBlob(setLoadAudioProgress);
      if (blob) setAudioBlob(blob);
    } catch (err) {
      console.error('Failed to download audio:', err);
    } finally {
      setIsLoadingAudio(false);
    }
  }, [transcription, fetchDeviceBlob]);

  // Re-attach the audio to a transcription made with keep_audio off: take the
  // blob already loaded (or pull it from the device), POST it to the server,
  // then flip audio_available/keep_audio from the server's answer.
  const handleSaveAudioToServer = useCallback(async () => {
    if (!transcription || transcription.audio_available) return;
    setIsSavingAudio(true);
    setSaveAudioError(null);
    setSaveAudioProgress(0);
    try {
      let blob = audioBlob;
      if (!blob) {
        // Device transfer takes the first half of the bar, upload the second.
        blob = await fetchDeviceBlob((pct) => setSaveAudioProgress(Math.round(pct / 2)));
        if (!blob) {
          setSaveAudioError('Recording not found on the device');
          return;
        }
        setAudioBlob(blob);
      }
      const updated = await transcriptionsApi.attachAudio(
        transcription.id,
        blob,
        transcription.original_filename,
        (fraction) => setSaveAudioProgress(50 + Math.round(fraction * 50)),
      );
      setTranscription(updated);
      setSaveAudioProgress(100);
    } catch (err) {
      console.error('Failed to save audio on server:', err);
      setSaveAudioError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSavingAudio(false);
    }
  }, [transcription, audioBlob, fetchDeviceBlob]);

  // Save the loaded audio to the user's computer. HiDock .hda files come back
  // from the device as WAV, so give the download a .wav extension in that case.
  const handleDownloadAudio = useCallback(() => {
    if (!audioBlob || !transcription) return;
    let name = transcription.original_filename || `audio-${transcription.id}`;
    if (audioBlob.type === 'audio/wav' && !/\.wav$/i.test(name)) {
      name = name.replace(/\.[^.]+$/, '') + '.wav';
    }
    const url = URL.createObjectURL(audioBlob);
    const a = document.createElement('a');
    a.href = url;
    a.download = name;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }, [audioBlob, transcription]);

  // Auto-load audio from server if it's available and kept
  useEffect(() => {
    if (transcription?.audio_available && transcription?.keep_audio && !audioBlob && !isLoadingAudio) {
      handleLoadAudioFromServer();
    }
  }, [transcription?.id, transcription?.audio_available, transcription?.keep_audio]);

  const togglePlayback = useCallback(() => {
    const audio = audioRef.current;
    if (!audio) return;
    // The button follows the element (onPlay / onPause below), which also
    // stops by itself: at the end, or when it cannot decode what it is given
    if (audio.paused) {
      audio.play().catch((err) => console.warn('[OpenHiNotes] Playback did not start:', err));
    } else {
      audio.pause();
    }
  }, []);

  const handleSeekAudio = useCallback((time: number) => {
    const audio = audioRef.current;
    if (!audio) return;
    audio.currentTime = time;
    setPlaybackTime(time);
    if (audio.paused) audio.play().catch((err) => console.warn('[OpenHiNotes] Playback did not start:', err));
  }, []);

  const handleSeekSlider = useCallback((e: React.ChangeEvent<HTMLInputElement>) => {
    const t = parseFloat(e.target.value);
    if (audioRef.current) { audioRef.current.currentTime = t; setPlaybackTime(t); }
  }, []);

  const handleVolumeChange = useCallback((e: React.ChangeEvent<HTMLInputElement>) => {
    const v = parseFloat(e.target.value);
    if (audioRef.current) audioRef.current.volume = v;
    setVolume(v);
  }, []);

  // Phase 6.4 — keyboard shortcuts on the transcription detail page.
  // The detail page has its own custom audio element, so we wire the
  // shortcuts directly into its play/seek/speed handlers. Inactive when
  // there's no audio or the user is typing into an input/textarea.
  const PLAYBACK_SPEEDS = [1, 1.25, 1.5, 2, 0.75] as const;
  const [playbackRate, setPlaybackRate] = useState<number>(1);

  const cyclePlaybackSpeed = useCallback(() => {
    const audio = audioRef.current;
    if (!audio) return;
    const idx = PLAYBACK_SPEEDS.indexOf(playbackRate as typeof PLAYBACK_SPEEDS[number]);
    const next = PLAYBACK_SPEEDS[(idx + 1) % PLAYBACK_SPEEDS.length];
    audio.playbackRate = next;
    setPlaybackRate(next);
  }, [playbackRate]);

  useEffect(() => {
    const isEditable = (el: EventTarget | null) => {
      if (!(el instanceof HTMLElement)) return false;
      const tag = el.tagName.toLowerCase();
      if (tag === 'input' || tag === 'textarea' || tag === 'select') return true;
      if (el.isContentEditable) return true;
      return false;
    };
    const handler = (e: KeyboardEvent) => {
      if (!audioRef.current) return;
      if (isEditable(e.target)) return;
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const audio = audioRef.current;
      switch (e.key) {
        case ' ':
        case 'Spacebar':
          e.preventDefault();
          togglePlayback();
          break;
        case 'ArrowLeft': {
          e.preventDefault();
          const next = Math.max(0, audio.currentTime - 5);
          audio.currentTime = next;
          setPlaybackTime(next);
          break;
        }
        case 'ArrowRight': {
          e.preventDefault();
          const max = audio.duration || 0;
          const next = Math.min(max, audio.currentTime + 5);
          audio.currentTime = next;
          setPlaybackTime(next);
          break;
        }
        case 's':
        case 'S':
          e.preventDefault();
          cyclePlaybackSpeed();
          break;
        default:
          break;
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [togglePlayback, cyclePlaybackSpeed]);

  const fmtTime = (s: number) => {
    if (!s || !isFinite(s)) return '0:00';
    return `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
  };

  const handleDeleteSummary = async (summaryId: string) => {
    if (!window.confirm('Delete this summary?')) return;
    try {
      await summariesApi.deleteSummary(summaryId);
      setSummaries((prev) => prev.filter((s) => s.id !== summaryId));
      if (openSummaryId === summaryId) setOpenSummaryId(null);
    } catch (error) {
      console.error('Failed to delete summary:', error);
    }
  };

  const handleExportSummaryMarkdown = useCallback((summary: Summary) => {
    const title = transcription?.title || transcription?.original_filename || 'Summary';
    const cleanTitle = title.replace(/\.[^/.]+$/, '');
    const markdownText = `# Summary - ${title}
Date: ${format(parseServerDate(summary.created_at), 'MMM d, yyyy HH:mm')}
Model: ${summary.model_used}

${summary.content}
`;
    const blob = new Blob([markdownText], { type: 'text/markdown' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${cleanTitle}_Summary.md`;
    a.click();
    URL.revokeObjectURL(url);
  }, [transcription]);

  const handleExportSummaryPDF = useCallback((summary: Summary) => {
    const isDark = document.documentElement.classList.contains('dark');
    const title = transcription?.title || transcription?.original_filename || 'Summary';
    const htmlContent = `
      <div class="container">
        <h1>Summary - ${title}</h1>
        <div class="meta">${format(parseServerDate(summary.created_at), 'MMM d, yyyy HH:mm')} &bull; ${summary.model_used}</div>
        <div class="markdown-content">${formatMarkdown(summary.content)}</div>
      </div>
    `;
    
    const printWindow = window.open('', '_blank');
    if (!printWindow) {
      alert('Please allow popups to export as PDF');
      return;
    }

    const bgColor = isDark ? '#0f172a' : '#ffffff';
    const textColor = isDark ? '#1f2937' : '#1f2937'; // Note: pure black on white prints better for light mode
    const metaColor = isDark ? '#94a3b8' : '#6b7280';
    const borderColor = isDark ? '#334155' : '#e5e7eb';
    const quoteBg = isDark ? '#1e293b' : '#f9fafb';
    const quoteBorder = isDark ? '#3b82f6' : '#d1d5db';
    const tableHeadBg = isDark ? '#1e293b' : '#f9fafb';
    const tableHeadText = isDark ? '#ffffff' : '#111827';

    printWindow.document.write(`
      <html>
        <head>
          <title>Summary - ${title}</title>
          <link href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&display=swap" rel="stylesheet">
          <style>
            @page {
              size: auto;
              margin: 0mm;
            }
            body {
              font-family: 'Inter', system-ui, -apple-system, sans-serif;
              background-color: ${bgColor};
              color: ${isDark ? textColor : '#111827'};
              line-height: 1.6;
              padding: 20mm;
              font-size: 14px;
            }
            .container {
              max-width: 800px;
              margin: 0 auto;
            }
            h1 {
              font-size: 26px;
              font-weight: 700;
              margin-top: 0;
              margin-bottom: 8px;
              color: ${isDark ? '#ffffff' : '#111827'};
            }
            h2 { font-size: 20px; font-weight: 700; margin-top: 24px; margin-bottom: 12px; }
            h3 { font-size: 16px; font-weight: 600; margin-top: 20px; margin-bottom: 8px; }
            h4 { font-size: 14px; font-weight: 600; margin-top: 16px; margin-bottom: 6px; }
            .meta {
              font-size: 12px;
              color: ${metaColor};
              margin-bottom: 24px;
              border-bottom: 1px solid ${borderColor};
              padding-bottom: 12px;
            }
            p { margin-bottom: 16px; }
            ul { list-style-type: disc; padding-left: 24px; margin: 12px 0; }
            ol { list-style-type: decimal; padding-left: 24px; margin: 12px 0; }
            li { margin-bottom: 6px; }
            .checkbox-item { display: flex; align-items: flex-start; gap: 8px; margin-bottom: 6px; page-break-inside: avoid; }
            .checkbox-toggle { margin-top: 4px; width: 14px; height: 14px; border: 1px solid ${borderColor}; border-radius: 3px; }
            blockquote {
              border-left: 4px solid ${quoteBorder};
              background-color: ${quoteBg};
              padding: 12px 16px;
              font-style: italic;
              margin: 16px 0;
              border-radius: 0 8px 8px 0;
              page-break-inside: avoid;
            }
            table {
              width: 100%;
              border-collapse: collapse;
              margin: 20px 0;
              font-size: 13px;
              page-break-inside: auto;
            }
            tr {
              page-break-inside: avoid;
              page-break-after: auto;
            }
            th, td {
              border: 1px solid ${borderColor};
              padding: 10px 12px;
            }
            th {
              background-color: ${tableHeadBg};
              color: ${tableHeadText};
              font-weight: 600;
            }
            a { color: ${isDark ? '#60a5fa' : '#2563eb'}; text-decoration: underline; }
            pre { background-color: ${isDark ? '#1e293b' : '#f3f4f6'}; padding: 12px; border-radius: 6px; overflow-x: auto; font-family: monospace; font-size: 12px; margin: 12px 0; }
            code { background-color: ${isDark ? '#1e293b' : '#f3f4f6'}; padding: 2px 4px; border-radius: 4px; font-family: monospace; font-size: 12px; }
          </style>
        </head>
        <body>
          ${htmlContent}
          <script>
            window.onload = function() {
              window.print();
              window.close();
            };
          </script>
        </body>
      </html>
    `);
    printWindow.document.close();
  }, [transcription]);

  /** Persist checkbox toggle in summary markdown. */
  const handleSummaryContentChange = useCallback(async (summaryId: string, newContent: string) => {
    // Optimistic update
    setSummaries((prev) => prev.map((s) => s.id === summaryId ? { ...s, content: newContent } : s));
    try {
      await summariesApi.updateContent(summaryId, newContent);
    } catch (err) {
      console.error('Failed to update summary content:', err);
    }
  }, []);

  if (isLoading) {
    return (
      <Layout title="Transcription">
        <div className="flex items-center justify-center py-12">
          <Loader className="w-8 h-8 animate-spin" />
        </div>
      </Layout>
    );
  }

  if (!transcription) {
    return (
      <Layout title="Transcription">
        <div className="text-center py-12">
          <p className="text-gray-600 dark:text-gray-400 mb-4">Transcription not found</p>
          <button
            onClick={() => navigate('/transcriptions')}
            className="px-4 py-2 bg-blue-600 hover:bg-blue-700 text-white rounded-lg"
          >
            Back to Transcriptions
          </button>
        </div>
      </Layout>
    );
  }

  const displayTitle = transcription.title || transcription.original_filename;
  const doneSummaries = summaries.filter((s) => s.status === 'completed');
  const jobSummaries = summaries.filter((s) => s.status !== 'completed');
  const openSummary = doneSummaries.find((s) => s.id === openSummaryId) || null;
  const templateNameById = new Map(templates.map((t) => [t.id, t.name]));
  const baseName = (transcription.title || transcription.original_filename).replace(/\.[^/.]+$/, '');

  const formatTs = (seconds: number) => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = Math.floor(seconds % 60);
    const ms = Math.round((seconds % 1) * 1000);
    return h > 0
      ? `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(ms).padStart(3, '0')}`
      : `${m}:${String(s).padStart(2, '0')}.${String(ms).padStart(3, '0')}`;
  };

  const downloadFile = (content: string, filename: string, mime: string) => {
    const blob = new Blob([content], { type: mime });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.click();
    URL.revokeObjectURL(url);
  };

  const handleDownloadJSON = () => {
    const data = {
      title: transcription.title,
      original_filename: transcription.original_filename,
      language: transcription.language,
      audio_duration: transcription.audio_duration,
      speakers: transcription.speakers,
      segments: transcription.segments.map((seg) => ({
        start: seg.start,
        end: seg.end,
        speaker: seg.speaker ? (transcription.speakers[seg.speaker] || seg.speaker) : null,
        speaker_id: seg.speaker || null,
        text: seg.text,
      })),
      text: transcription.text,
    };
    downloadFile(JSON.stringify(data, null, 2), `${baseName}.json`, 'application/json');
  };

  const handleDownloadTXT = () => {
    const lines = transcription.segments.map((seg) => {
      const speaker = seg.speaker ? (transcription.speakers[seg.speaker] || seg.speaker) : 'Unknown';
      return `[${formatTs(seg.start)} - ${formatTs(seg.end)}] ${speaker}: ${seg.text}`;
    });
    downloadFile(lines.join('\n'), `${baseName}.txt`, 'text/plain');
  };

  const handleExport = (fmt: string) => {
    setShowExportMenu(false);
    const token = localStorage.getItem('auth_token');
    const url = `/api/transcriptions/${transcription.id}/export?format=${fmt}`;
    // Use anchor click so the browser triggers a download with the correct filename
    const a = document.createElement('a');
    a.href = token ? `${url}&token=${token}` : url;
    // Let the server provide the filename via Content-Disposition
    a.setAttribute('download', '');
    // Use fetch + blob for authenticated requests
    fetch(url, { headers: { Authorization: `Bearer ${token}` } })
      .then((r) => r.blob())
      .then((blob) => {
        const objectUrl = URL.createObjectURL(blob);
        a.href = objectUrl;
        a.click();
        URL.revokeObjectURL(objectUrl);
      });
  };

  return (
    <Layout title={displayTitle}>
      <div className="space-y-6">
        {/* Editable Title */}
        <div className="flex items-start gap-3 flex-wrap">
          <div className="flex items-center gap-3 min-w-0 flex-1">
          {isEditingTitle ? (
            <input
              ref={titleInputRef}
              type="text"
              value={editTitle}
              onChange={(e) => setEditTitle(e.target.value)}
              onKeyDown={handleTitleKeyDown}
              onBlur={handleSaveTitle}
              className="flex-1 text-2xl font-bold bg-transparent text-gray-900 dark:text-white border-b-2 border-primary-500 focus:outline-none focus:border-primary-600 py-1 min-w-0"
              maxLength={255}
            />
          ) : (
            <button
              onClick={handleStartEditTitle}
              className="group flex items-center gap-2 text-left min-w-0"
              title="Click to rename"
            >
              <h1 className="text-2xl font-bold text-gray-900 dark:text-white group-hover:text-primary-600 dark:group-hover:text-primary-400 transition-colors truncate">
                {displayTitle}
              </h1>
              <Pencil className="w-4 h-4 text-gray-400 dark:text-gray-500 opacity-0 group-hover:opacity-100 transition-opacity flex-shrink-0" />
            </button>
          )}
          {transcription.title && (
            <span className="text-sm text-gray-500 dark:text-gray-400 truncate hidden sm:inline" title={transcription.original_filename}>
              ({transcription.original_filename})
            </span>
          )}
          </div>

          {/* Permission badge + action buttons */}
          <div className="flex items-center gap-2 ml-auto flex-shrink-0 flex-wrap justify-end">
            {/* Permission indicator for non-owners */}
            {permissionLevel && permissionLevel !== 'owner' && (
              <span
                className={`inline-flex items-center gap-1 px-2 py-1 text-xs font-medium rounded-full ${
                  permissionLevel === 'write'
                    ? 'bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-300'
                    : 'bg-gray-100 dark:bg-gray-700 text-gray-600 dark:text-gray-400'
                }`}
              >
                {permissionLevel === 'read' ? (
                  <><Eye className="w-3 h-3" /> Read only</>
                ) : (
                  <><Pencil className="w-3 h-3" /> Can edit</>
                )}
              </span>
            )}

            {/* Pin toggle (anyone who can view) */}
            {permissionLevel && (
              <button
                onClick={async () => {
                  try {
                    const updated = await transcriptionsApi.setPinned(
                      transcription.id,
                      !transcription.is_pinned,
                    );
                    setTranscription(updated);
                  } catch (err) {
                    console.error('Failed to toggle pin:', err);
                  }
                }}
                className={`inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium rounded-lg transition-colors ${
                  transcription.is_pinned
                    ? 'text-amber-700 dark:text-amber-300 bg-amber-50 dark:bg-amber-900/20 hover:bg-amber-100 dark:hover:bg-amber-900/30'
                    : 'text-gray-700 dark:text-gray-300 bg-gray-100 dark:bg-gray-700 hover:bg-gray-200 dark:hover:bg-gray-600'
                }`}
                title={transcription.is_pinned ? 'Unpin' : 'Pin to top of lists'}
              >
                <Pin className="w-3.5 h-3.5" />
                {transcription.is_pinned ? 'Pinned' : 'Pin'}
              </button>
            )}

            {/* Share button (owner only) */}
            {isOwner && (
              <button
                onClick={() => setShowShareModal(true)}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-primary-700 dark:text-primary-300 bg-primary-50 dark:bg-primary-900/20 hover:bg-primary-100 dark:hover:bg-primary-900/30 rounded-lg transition-colors"
                title="Share this transcription"
              >
                <Share2 className="w-3.5 h-3.5" />
                Share
              </button>
            )}

            {/* Delete (owner only) - Phase 6 follow-up */}
            {isOwner && (
              <button
                onClick={handleDeleteTranscription}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-red-700 dark:text-red-300 bg-red-50 dark:bg-red-900/20 hover:bg-red-100 dark:hover:bg-red-900/30 rounded-lg transition-colors"
                title="Delete this transcription"
              >
                <Trash2 className="w-3.5 h-3.5" />
                Delete
              </button>
            )}

            {/* Phase 6 follow-up — download audio of a FAILED transcription
                (1 h retention window) so the user can debug and re-upload. */}
            {transcription.status === 'failed' && transcription.audio_available && (
              <button
                onClick={async () => {
                  try {
                    const url = await transcriptionsApi.getAudioBlobUrl(transcription.id);
                    const a = document.createElement('a');
                    a.href = url;
                    a.download = transcription.original_filename || `audio-${transcription.id}`;
                    document.body.appendChild(a);
                    a.click();
                    document.body.removeChild(a);
                    setTimeout(() => URL.revokeObjectURL(url), 30_000);
                  } catch (err) {
                    alert(`Could not download audio: ${err instanceof Error ? err.message : err}`);
                  }
                }}
                title="Download audio for debugging (1 h window)"
                className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-amber-700 dark:text-amber-300 bg-amber-50 dark:bg-amber-900/20 hover:bg-amber-100 dark:hover:bg-amber-900/30 rounded-lg transition-colors"
              >
                <Download className="w-3.5 h-3.5" />
                Download audio
              </button>
            )}

            {/* Export dropdown */}
            {transcription.status === 'completed' && (
              <div className="relative" ref={exportMenuRef}>
                <button
                  onClick={() => setShowExportMenu((v) => !v)}
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium text-gray-700 dark:text-gray-300 bg-gray-100 dark:bg-gray-700 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg transition-colors"
                >
                  <Download className="w-3.5 h-3.5" />
                  Export
                  <ChevronDown className="w-3 h-3" />
                </button>
                {showExportMenu && (
                  <div className="absolute right-0 mt-1 w-44 bg-white dark:bg-gray-800 border border-gray-200 dark:border-gray-700 rounded-lg shadow-lg z-20 overflow-hidden">
                    {(isWhisper
                      ? [
                          { fmt: 'txt', label: 'Plain Text (.txt)' },
                          { fmt: 'md',  label: 'Markdown (.md)' },
                          { fmt: 'docx', label: 'Word (.docx)' },
                        ]
                      : [
                          { fmt: 'txt',  label: 'Plain Text (.txt)' },
                          { fmt: 'srt',  label: 'Subtitles (.srt)' },
                          { fmt: 'vtt',  label: 'WebVTT (.vtt)' },
                          { fmt: 'md',   label: 'Markdown (.md)' },
                          { fmt: 'docx', label: 'Word (.docx)' },
                        ]
                    ).map(({ fmt, label }) => (
                      <button
                        key={fmt}
                        onClick={() => handleExport(fmt)}
                        className="w-full text-left px-4 py-2.5 text-sm text-gray-700 dark:text-gray-300 hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors"
                      >
                        {label}
                      </button>
                    ))}
                    <div className="border-t border-gray-100 dark:border-gray-700" />
                    <button
                      onClick={() => { setShowExportMenu(false); handleDownloadJSON(); }}
                      className="w-full text-left px-4 py-2.5 text-sm text-gray-500 dark:text-gray-400 hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors"
                    >
                      Raw JSON (.json)
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        </div>

        <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-5 gap-3 sm:gap-4">
          <div className="bg-white dark:bg-gray-800 rounded-lg p-4 border border-gray-200 dark:border-gray-700">
            <p className="text-xs text-gray-600 dark:text-gray-400 mb-1">Language</p>
            <p className="font-semibold text-gray-900 dark:text-white uppercase">
              {transcription.language}
            </p>
          </div>
          <div className="bg-white dark:bg-gray-800 rounded-lg p-4 border border-gray-200 dark:border-gray-700">
            <p className="text-xs text-gray-600 dark:text-gray-400 mb-1">Duration</p>
            <p className="font-semibold text-gray-900 dark:text-white">
              {transcription.audio_duration
                ? `${Math.ceil(transcription.audio_duration / 60)} min`
                : '-'}
            </p>
          </div>
          <div className="bg-white dark:bg-gray-800 rounded-lg p-4 border border-gray-200 dark:border-gray-700">
            <p className="text-xs text-gray-600 dark:text-gray-400 mb-1">Status</p>
            <p className="font-semibold text-gray-900 dark:text-white capitalize">
              {transcription.status === 'queued'
                ? `Queued (#${transcription.queue_position || '?'})`
                : transcription.status === 'processing'
                  ? `Processing${transcription.progress ? ` ${Math.round(transcription.progress)}%` : ''}`
                  : transcription.status}
            </p>
            {transcription.status === 'processing' && transcription.progress != null && (
              <div className="mt-2 w-full bg-gray-200 dark:bg-gray-600 rounded-full h-1.5">
                <div
                  className="bg-blue-500 h-1.5 rounded-full transition-all duration-500"
                  style={{ width: `${Math.max(2, transcription.progress)}%` }}
                />
              </div>
            )}
          </div>
          <div className="bg-white dark:bg-gray-800 rounded-lg p-4 border border-gray-200 dark:border-gray-700">
            <p className="text-xs text-gray-600 dark:text-gray-400 mb-1">Date</p>
            <p className="font-semibold text-gray-900 dark:text-white">
              {format(new Date(transcription.created_at), 'MMM d, yyyy')}
            </p>
          </div>
          <div className="bg-white dark:bg-gray-800 rounded-lg p-4 border border-gray-200 dark:border-gray-700">
            <p className="text-xs text-gray-600 dark:text-gray-400 mb-1">Collections</p>
            {(() => {
              const byId = new Map(collections.map((c) => [c.id, c]));
              const current = knownCollections(transcription.collection_ids, byId);
              const isOwner = transcription.permission_level === 'owner' || !transcription.permission_level;
              const canEditColl = (c: Collection) => !c.permission_level || c.permission_level === 'owner' || c.permission_level === 'write';
              const addable = collections.filter((c) => canEditColl(c) && !transcription.collection_ids.includes(c.id));
              return (
                <div className="flex flex-wrap items-center gap-1">
                  {current.map((c) => (
                    <CollectionBadge
                      key={c.id}
                      collection={c}
                      onClick={() => navigate(`/collections/${c.id}`)}
                      title="Open the collection"
                      onRemove={canEditColl(c) || isOwner ? () => handleRemoveFromCollection(c.id) : undefined}
                    />
                  ))}
                  {addable.length > 0 && (
                    <select
                      value=""
                      onChange={(e) => handleAddToCollection(e.target.value)}
                      className="text-xs text-gray-700 dark:text-gray-300 bg-white dark:bg-gray-800 border border-gray-300 dark:border-gray-600 rounded-full px-2 py-0.5 focus:outline-none focus:ring-2 focus:ring-primary-500 cursor-pointer"
                      title="Add to one of your collections (it stays in the others)"
                    >
                      <option value="">+ Add…</option>
                      {addable.map((c) => (
                        <option key={c.id} value={c.id}>{c.name}</option>
                      ))}
                    </select>
                  )}
                  {current.length === 0 && addable.length === 0 && (
                    <span className="text-sm text-gray-400">—</span>
                  )}
                </div>
              );
            })()}
          </div>
        </div>

        {/* Audio player */}
        {audioSrc && (
          <audio
            ref={audioRef}
            src={audioSrc}
            onTimeUpdate={(e) => {
              // Low priority: typing in the transcript must not wait for playback re-renders
              const t = e.currentTarget.currentTime;
              startTransition(() => setPlaybackTime(t));
            }}
            onLoadedMetadata={(e) => {
              const d = e.currentTarget.duration;
              if (isFinite(d) && d > 0) setAudioDuration(d);
            }}
            onDurationChange={(e) => {
              const d = e.currentTarget.duration;
              if (isFinite(d) && d > 0) setAudioDuration(d);
            }}
            onPlay={() => { setIsPlaying(true); setAudioError(null); }}
            onPause={() => setIsPlaying(false)}
            onEnded={() => setIsPlaying(false)}
            onError={(e) => {
              const error = e.currentTarget.error;
              console.warn('[OpenHiNotes] The audio element stopped:', error?.code, error?.message);
              setIsPlaying(false);
              setAudioError(
                error?.code === 3 ? 'The browser could not decode this audio'
                  : error?.code === 4 ? 'The browser cannot play this audio format'
                    : 'Playback failed',
              );
            }}
          />
        )}
        {transcription.status === 'completed' && (
          <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 overflow-hidden">
            {audioBlob ? (
              <div className="px-5 py-4 space-y-3">
                <div className="flex items-center gap-3">
                  <button
                    onClick={togglePlayback}
                    className="flex-shrink-0 p-2.5 bg-primary-600 hover:bg-primary-700 text-white rounded-full transition-colors shadow-sm"
                  >
                    {isPlaying ? <Pause className="w-4 h-4" /> : <Play className="w-4 h-4" />}
                  </button>
                  <input
                    type="range"
                    min="0"
                    max={audioDuration || 0}
                    step="0.1"
                    value={playbackTime}
                    onChange={handleSeekSlider}
                    className="flex-1 h-2 bg-gray-200 dark:bg-gray-600 rounded-lg appearance-none cursor-pointer accent-primary-600"
                  />
                  <span className="text-xs text-gray-500 dark:text-gray-400 w-24 text-right tabular-nums flex-shrink-0">
                    {fmtTime(playbackTime)} / {fmtTime(audioDuration)}
                  </span>
                </div>
                <div className="flex items-center gap-2 flex-wrap">
                  <Volume2 className="w-3.5 h-3.5 text-gray-400 flex-shrink-0" />
                  <input
                    type="range"
                    min="0"
                    max="1"
                    step="0.05"
                    value={volume}
                    onChange={handleVolumeChange}
                    className="w-24 h-1.5 bg-gray-200 dark:bg-gray-600 rounded-lg appearance-none cursor-pointer accent-primary-600"
                  />
                  <button
                    onClick={cyclePlaybackSpeed}
                    title="Playback speed (press S)"
                    className="text-[11px] font-mono px-2 py-0.5 rounded bg-gray-100 dark:bg-gray-700 text-gray-700 dark:text-gray-200 hover:bg-gray-200 dark:hover:bg-gray-600 transition-colors"
                  >
                    {playbackRate.toFixed(2).replace(/0$/, '')}×
                  </button>
                  <span className="text-[10px] text-gray-400 dark:text-gray-500 ml-1 hidden sm:inline">
                    <kbd>Space</kbd> play · <kbd>←/→</kbd> 5s · <kbd>S</kbd> speed
                  </span>
                  {isPlaying && (
                    <span className="ml-2 inline-flex items-center gap-1 text-[10px] font-medium text-primary-600 dark:text-primary-400">
                      <Disc3 className="w-3 h-3 animate-spin" />
                      Playing
                    </span>
                  )}
                  {audioError && (
                    <span role="alert" className="ml-2 text-[10px] font-medium text-amber-700 dark:text-amber-400">
                      {audioError}
                    </span>
                  )}
                  <span className="ml-auto inline-flex items-center gap-2">
                    {!transcription.audio_available && !isCombined && canEdit && keepAudioEnabled && (
                      <button
                        onClick={handleSaveAudioToServer}
                        disabled={isSavingAudio}
                        title="Store this audio on the server so it can be played back and used for voice profiles without the device"
                        className="px-2.5 py-1 text-xs font-medium bg-primary-600 hover:bg-primary-700 text-white rounded-md transition-colors disabled:opacity-50 disabled:cursor-not-allowed flex items-center gap-1.5"
                      >
                        {isSavingAudio ? <Loader className="w-3.5 h-3.5 animate-spin" /> : <CloudUpload className="w-3.5 h-3.5" />}
                        {isSavingAudio ? `Saving… ${saveAudioProgress}%` : 'Save on server'}
                      </button>
                    )}
                    <button
                      onClick={handleDownloadAudio}
                      title="Download the audio to this computer"
                      className="px-2.5 py-1 text-xs font-medium rounded-md bg-gray-100 dark:bg-gray-700 text-gray-700 dark:text-gray-200 hover:bg-gray-200 dark:hover:bg-gray-600 transition-colors flex items-center gap-1.5"
                    >
                      <Download className="w-3.5 h-3.5" />
                      Download
                    </button>
                  </span>
                </div>
                {saveAudioError && (
                  <p className="text-xs text-red-600 dark:text-red-400">{saveAudioError}</p>
                )}
                {!isWhisper && (
                  <SpeakerTimeline
                    segments={transcription.segments}
                    speakers={transcription.speakers}
                    duration={audioDuration || transcription.audio_duration}
                    currentTime={playbackTime}
                    onSeek={handleSeekAudio}
                    colorFor={colorForSpeaker}
                    highlightSpeaker={timelineHover}
                    onHoverSpeaker={setTimelineHover}
                  />
                )}
              </div>
            ) : (
              <div className="px-5 py-4 space-y-2">
                <div className="flex items-center gap-3">
                  <Play className={`w-4 h-4 flex-shrink-0 ${
                    transcription.audio_available || sourceRecording || device?.connected
                      ? 'text-gray-400' : 'text-gray-300 dark:text-gray-600'
                  }`} />
                  <span className={`text-sm flex-1 ${
                    transcription.audio_available || sourceRecording || device?.connected
                      ? 'text-gray-600 dark:text-gray-400'
                      : 'text-gray-400 dark:text-gray-500'
                  }`}>
                    {transcription.audio_available
                      ? 'Audio stored on server'
                      : isCombined
                        ? 'Combined audio was not kept — re-combine with “Keep combined audio” enabled to play it back'
                        : noDeviceCopyMessage
                          ? noDeviceCopyMessage
                          : !device?.connected
                          ? (sourceLocation?.kind === 'other_device'
                            ? `Audio not available. Connect ${sourceLocation.device} to reload it`
                            : sourceLocation?.kind === 'orphan' && sourceLocation.device
                              ? sourceNotFoundMessage
                              : 'Audio not available — connect device to reload')
                          : deviceLookupState === 'checking'
                            ? 'Checking device for source recording…'
                            : deviceLookupState === 'not_found'
                              ? sourceNotFoundMessage
                              : 'Source recording available on device — click to load'}
                  </span>
                  {transcription.audio_available ? (
                    <button
                      onClick={handleLoadAudioFromServer}
                      disabled={isLoadingAudio}
                      className="px-4 py-1.5 text-sm font-medium bg-primary-600 hover:bg-primary-700 text-white rounded-lg transition-colors disabled:opacity-50 disabled:cursor-not-allowed flex items-center gap-2"
                    >
                      {isLoadingAudio ? <Loader className="w-3.5 h-3.5 animate-spin" /> : <Download className="w-3.5 h-3.5" />}
                      {isLoadingAudio ? `Loading… ${loadAudioProgress}%` : 'Load Audio'}
                    </button>
                  ) : isCombined ? null : (
                    <button
                      onClick={handleLoadAudio}
                      disabled={
                        isLoadingAudio ||
                        !device?.connected ||
                        deviceLookupState === 'checking' ||
                        deviceLookupState === 'not_found'
                      }
                      title={
                        !device?.connected
                          ? 'Connect your device to load audio'
                          : deviceLookupState === 'checking'
                            ? 'Checking device…'
                            : deviceLookupState === 'not_found'
                              ? sourceNotFoundMessage
                              : undefined
                      }
                      className="px-4 py-1.5 text-sm font-medium bg-primary-600 hover:bg-primary-700 text-white rounded-lg transition-colors disabled:opacity-50 disabled:cursor-not-allowed flex items-center gap-2"
                    >
                      {(isLoadingAudio || deviceLookupState === 'checking')
                        ? <Loader className="w-3.5 h-3.5 animate-spin" />
                        : <Download className="w-3.5 h-3.5" />}
                      {isLoadingAudio
                        ? `Loading… ${loadAudioProgress}%`
                        : deviceLookupState === 'checking'
                          ? 'Checking device…'
                          : 'Load from Device'}
                    </button>
                  )}
                  {!transcription.audio_available && !isCombined && canEdit && keepAudioEnabled && (
                    <button
                      onClick={handleSaveAudioToServer}
                      disabled={
                        isSavingAudio ||
                        isLoadingAudio ||
                        !device?.connected ||
                        deviceLookupState === 'checking' ||
                        deviceLookupState === 'not_found'
                      }
                      title={
                        !device?.connected
                          ? 'Connect your device to fetch the recording'
                          : 'Pull the recording from the device and store it on the server'
                      }
                      className="px-4 py-1.5 text-sm font-medium rounded-lg border border-primary-600 text-primary-700 dark:text-primary-300 hover:bg-primary-50 dark:hover:bg-primary-900/30 transition-colors disabled:opacity-50 disabled:cursor-not-allowed flex items-center gap-2"
                    >
                      {isSavingAudio ? <Loader className="w-3.5 h-3.5 animate-spin" /> : <CloudUpload className="w-3.5 h-3.5" />}
                      {isSavingAudio ? `Saving… ${saveAudioProgress}%` : 'Save on server'}
                    </button>
                  )}
                </div>
                {(isLoadingAudio || isSavingAudio) && (
                  <div className="w-full bg-gray-200 dark:bg-gray-600 rounded-full h-1.5 overflow-hidden">
                    <div
                      className="bg-primary-600 h-1.5 rounded-full transition-all duration-200"
                      style={{ width: `${isSavingAudio ? saveAudioProgress : loadAudioProgress}%` }}
                    />
                  </div>
                )}
                {saveAudioError && (
                  <p className="text-xs text-red-600 dark:text-red-400">{saveAudioError}</p>
                )}
              </div>
            )}
          </div>
        )}

        {isCombined && (
          <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-4">
            <div className="flex items-center gap-2 mb-2">
              <Disc3 className="w-4 h-4 text-primary-600 dark:text-primary-400" />
              <h3 className="text-sm font-semibold text-gray-900 dark:text-white">
                Combined from {combinedSources.length} recordings
              </h3>
            </div>
            <ol className="list-decimal list-inside space-y-0.5 text-sm text-gray-600 dark:text-gray-400">
              {combinedSources.map((name, idx) => (
                <li key={`${name}-${idx}`} className="truncate" title={name}>
                  {name}
                </li>
              ))}
            </ol>
            <p className="mt-2 text-[11px] text-gray-400 dark:text-gray-500">
              Sources are listed in playback order. The original files were merged into one transcription.
            </p>
          </div>
        )}

        <UntranscribedNotice
          spans={transcription.untranscribed}
          onSeek={audioBlob ? handleSeekAudio : undefined}
        />

        <TranscriptReviewPanel
          transcription={transcription}
          enabled={reviewEnabled}
          canEdit={canEdit}
          onChange={setTranscription}
          onShowSegment={isWhisper ? undefined : showSegment}
          onAddToVocabulary={(heardAs, term) => setVocabularyDraft({ heardAs, term })}
        />

        {isWhisper ? (
          /* ── Whisper: clean note-style view (no speakers, no timeline) ── */
          <div className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-6">
            {transcription.text ? (
              <div className="prose prose-sm dark:prose-invert max-w-none text-gray-700 dark:text-gray-300 leading-relaxed whitespace-pre-wrap">
                {transcription.text}
              </div>
            ) : (
              <p className="text-gray-500 dark:text-gray-400 italic">No text yet — transcription may still be in progress.</p>
            )}
          </div>
        ) : (
          /* ── Record: full speaker-aware transcript viewer ── */
          <TranscriptionViewer
            transcription={transcription}
            onAddToVocabulary={(heardAs, term) => setVocabularyDraft({ heardAs, term })}
            currentTime={audioBlob ? playbackTime : undefined}
            onSeek={audioBlob ? handleSeekAudio : undefined}
            onSpeakerMerge={canEdit ? handleMergeSpeakers : undefined}
            onSegmentSplit={canEdit ? handleSplitSegment : undefined}
            onMatchDecision={canEdit ? handleMatchDecision : undefined}
            canEnroll={!!transcription.audio_available}
            onSpeakerUpdate={canEdit ? async (speakerId, newName) => {
              if (!transcription) return;
              const updatedSpeakers = { ...transcription.speakers, [speakerId]: newName };
              try {
                const updated = await transcriptionsApi.updateSpeakers(transcription.id, updatedSpeakers);
                setTranscription(updated);
              } catch (error) {
                console.error('Failed to update speaker:', error);
              }
            } : undefined}
            onSegmentReassign={canEdit ? async (segmentIndex, newSpeaker, newSpeakerName) => {
              if (!transcription) return;
              try {
                const updated = await transcriptionsApi.reassignSegmentSpeaker(
                  transcription.id,
                  [segmentIndex],
                  newSpeaker,
                  newSpeakerName,
                );
                setTranscription(updated);
              } catch (error) {
                console.error('Failed to reassign segment speaker:', error);
              }
            } : undefined}
            onSegmentTextUpdate={canEdit ? async (segmentIndex, newText) => {
              if (!transcription) return;
              try {
                const updated = await transcriptionsApi.updateSegmentText(
                  transcription.id,
                  segmentIndex,
                  newText,
                );
                setTranscription(updated);
              } catch (error) {
                console.error('Failed to update segment text:', error);
                throw error;
              }
            } : undefined}
            onFindReplace={canEdit ? async (find, replace, caseSensitive) => {
              if (!transcription) return;
              const updated = await transcriptionsApi.findAndReplace(
                transcription.id,
                find,
                replace,
                caseSensitive,
              );
              setTranscription(updated);
            } : undefined}
            onSegmentTextsRestore={canEdit ? async (updates) => {
              if (!transcription) return;
              const updated = await transcriptionsApi.updateSegmentTexts(transcription.id, updates);
              setTranscription(updated);
            } : undefined}
          />
        )}

        {transcription.status === 'completed' && (
          <>
            {matchError && (
              <p className="text-sm text-red-600 dark:text-red-400">{matchError}</p>
            )}
            {!isWhisper && (showSpeakerEditor ? (
              <SpeakerEditor
                speakers={transcription.speakers}
                segments={transcription.segments}
                onSave={handleSaveSpeakers}
                onMerge={canEdit ? handleMergeSpeakers : undefined}
                speakerMatches={transcription.speaker_matches}
                voiceSources={voiceSources}
                onEnroll={handleEnrollSpeaker}
                canEnrollOthers={authUser?.role === 'admin'}
                selfName={authUser?.display_name || ''}
              />
            ) : (
              <button
                onClick={() => setShowSpeakerEditor(true)}
                className="px-4 py-2 bg-blue-600 hover:bg-blue-700 text-white rounded-lg font-medium transition-colors"
              >
                Edit Speaker Names
              </button>
            ))}

            <div className="bg-white dark:bg-gray-800 rounded-lg p-6 border border-gray-200 dark:border-gray-700">
              <label className="block text-sm font-semibold text-gray-900 dark:text-white mb-3">
                Notes
              </label>
              <textarea
                value={notes}
                onChange={(e) => setNotes(e.target.value)}
                onBlur={handleSaveNotes}
                rows={4}
                placeholder="Add notes about this transcription..."
                className="w-full px-4 py-2 bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded-lg focus:outline-none focus:ring-2 focus:ring-blue-500 resize-none"
              />
              {isSavingNotes && (
                <p className="text-xs text-gray-500 dark:text-gray-400 mt-2">Saving...</p>
              )}
            </div>

            {/* Summaries Section */}
            <div className="bg-white dark:bg-gray-800 rounded-lg p-6 border border-gray-200 dark:border-gray-700">
              <h3 className="text-lg font-bold text-gray-900 dark:text-white mb-4">
                Summaries {doneSummaries.length > 0 && <span className="text-sm font-normal text-gray-500">({doneSummaries.length})</span>}
              </h3>

              {/* Queued / running / failed doneSummaries */}
              {jobSummaries.length > 0 && (
                <div className="mb-4 space-y-2">
                  {jobSummaries.map((s) => (
                    <SummaryJobCard
                      key={s.id}
                      summary={s}
                      templateName={s.template_id ? templateNameById.get(s.template_id) : 'Custom prompt'}
                      onCancel={handleCancelSummary}
                      onRetry={handleRetrySummary}
                      onDelete={handleDeleteSummary}
                    />
                  ))}
                </div>
              )}

              {doneSummaries.length === 1 ? (
                /* Single summary: show inline with delete button */
                <div className="mb-6">
                  <div className="p-4 bg-gray-50 dark:bg-gray-700 rounded-lg border border-gray-200 dark:border-gray-600">
                    <div className="flex items-start justify-between mb-2">
                      <p className="text-xs text-gray-500 dark:text-gray-400">
                        {format(parseServerDate(doneSummaries[0].created_at), 'MMM d, yyyy HH:mm')} &bull;{' '}
                        {doneSummaries[0].model_used}
                      </p>
                      <div className="flex items-center gap-2">
                        <CopyMarkdownButton
                          content={doneSummaries[0].content}
                          label="Copy"
                          className="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium text-gray-700 dark:text-gray-300 bg-gray-100 dark:bg-gray-700 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg transition-colors"
                        />
                        <div className="relative" ref={activeExportSummaryId === doneSummaries[0].id ? inlineExportRef : null}>
                          <button
                            onClick={() => setActiveExportSummaryId(activeExportSummaryId === doneSummaries[0].id ? null : doneSummaries[0].id)}
                            className="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium text-gray-700 dark:text-gray-300 bg-gray-100 dark:bg-gray-700 hover:bg-gray-200 dark:hover:bg-gray-600 rounded-lg transition-colors"
                          >
                            <Download className="w-3 h-3" />
                            Export
                            <ChevronDown className="w-2.5 h-2.5" />
                          </button>
                          {activeExportSummaryId === doneSummaries[0].id && (
                            <div className="absolute right-0 mt-1 w-36 bg-white dark:bg-gray-800 border border-gray-200 dark:border-gray-700 rounded-lg shadow-lg z-20 overflow-hidden">
                              <button
                                onClick={() => { setActiveExportSummaryId(null); handleExportSummaryMarkdown(doneSummaries[0]); }}
                                className="w-full text-left px-3 py-2 text-xs text-gray-700 dark:text-gray-300 hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors"
                              >
                                Markdown (.md)
                              </button>
                              <button
                                onClick={() => { setActiveExportSummaryId(null); handleExportSummaryPDF(doneSummaries[0]); }}
                                className="w-full text-left px-3 py-2 text-xs text-gray-700 dark:text-gray-300 hover:bg-gray-50 dark:hover:bg-gray-700 transition-colors"
                              >
                                PDF Document (.pdf)
                              </button>
                            </div>
                          )}
                        </div>

                        <button
                          onClick={() => handleDeleteSummary(doneSummaries[0].id)}
                          className="p-1 text-gray-400 hover:text-red-500 transition-colors flex-shrink-0"
                          title="Delete summary"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>
                    <SummaryMeta summary={doneSummaries[0]} />
                    <InteractiveMarkdown
                      content={doneSummaries[0].content}
                      onContentChange={(c) => handleSummaryContentChange(doneSummaries[0].id, c)}
                      className="text-sm text-gray-700 dark:text-gray-300 leading-relaxed"
                    />
                  </div>
                </div>
              ) : doneSummaries.length > 1 ? (
                /* Multiple doneSummaries: show as tiles, click to open modal */
                <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-3 mb-6">
                  {doneSummaries.map((summary) => (
                    <div
                      key={summary.id}
                      onClick={() => setOpenSummaryId(summary.id)}
                      className="group relative p-4 bg-gray-50 dark:bg-gray-700 rounded-lg border border-gray-200 dark:border-gray-600 hover:border-blue-400 dark:hover:border-blue-500 cursor-pointer transition-all hover:shadow-md"
                    >
                      <div className="flex items-start justify-between mb-2">
                        <p className="text-xs text-gray-500 dark:text-gray-400">
                          {format(parseServerDate(summary.created_at), 'MMM d, yyyy HH:mm')}
                        </p>
                        <div className="flex items-center gap-1">
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              handleDeleteSummary(summary.id);
                            }}
                            className="p-1 text-gray-400 hover:text-red-500 opacity-0 group-hover:opacity-100 transition-all"
                            title="Delete summary"
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </button>
                          <Maximize2 className="w-3 h-3 text-gray-400 opacity-0 group-hover:opacity-100 transition-opacity" />
                        </div>
                      </div>
                      <p className="text-xs text-gray-400 dark:text-gray-500 mb-2">{summary.model_used}</p>
                      <p className="text-sm text-gray-700 dark:text-gray-300 line-clamp-4">
                        {summary.content.slice(0, 200)}{summary.content.length > 200 ? '...' : ''}
                      </p>
                    </div>
                  ))}
                </div>
              ) : null}

              {/* Summary modal */}
              {vocabularyDraft && (
                <AddToVocabularyModal
                  heardAs={vocabularyDraft.heardAs}
                  term={vocabularyDraft.term}
                  collections={collections.filter((c) =>
                    transcription.collection_ids.includes(c.id)
                    && (!c.permission_level || c.permission_level === 'owner' || c.permission_level === 'write'))}
                  onClose={() => setVocabularyDraft(null)}
                />
              )}
              {openSummary && (
                <SummaryModal
                  summary={openSummary}
                  onClose={() => setOpenSummaryId(null)}
                  onDelete={handleDeleteSummary}
                  onContentChange={(c) => handleSummaryContentChange(openSummary.id, c)}
                  onExportMarkdown={handleExportSummaryMarkdown}
                  onExportPDF={handleExportSummaryPDF}
                />
              )}

              {/* Generate summary controls */}
              <div className="space-y-4">
                {showCustomPrompt && (
                  <CustomPromptModal
                    templates={templates}
                    initialTemplateId={selectedTemplate}
                    recordingType={isWhisper ? 'whisper' : 'record'}
                    currentUser={authUser}
                    isGenerating={isGeneratingSummary}
                    onGenerate={(prompt) => runSummary({ customPrompt: prompt })}
                    onTemplateSaved={handleTemplateSaved}
                    onClose={() => setShowCustomPrompt(false)}
                    extraControls={
                      <ReasoningSelect
                        features={llmFeatures}
                        value={reasoningLevel}
                        onChange={setReasoningLevel}
                        disabled={isGeneratingSummary}
                      />
                    }
                  />
                )}
                <TemplateSelector
                  templates={templates}
                  value={selectedTemplate}
                  onChange={setSelectedTemplate}
                />
                {isWhisper && (
                  <label className="flex items-center gap-2 text-xs text-gray-500 dark:text-gray-400 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={showAllTemplates}
                      onChange={(e) => setShowAllTemplates(e.target.checked)}
                      className="rounded border-gray-300 dark:border-gray-600"
                    />
                    Show all templates
                  </label>
                )}
                <div className="flex gap-3">
                  <button
                    onClick={handleGenerateSummary}
                    disabled={isGeneratingSummary || !selectedTemplate}
                    className="flex-1 px-4 py-2 bg-blue-600 hover:bg-blue-700 text-white rounded-lg font-medium transition-colors disabled:opacity-50 flex items-center justify-center gap-2"
                  >
                    {isGeneratingSummary && <Loader className="w-4 h-4 animate-spin" />}
                    <Plus className="w-4 h-4" />
                    Generate Summary
                  </button>
                  <ReasoningSelect
                    features={llmFeatures}
                    value={reasoningLevel}
                    onChange={setReasoningLevel}
                    disabled={isGeneratingSummary}
                  />
                  <button
                    onClick={() => setShowCustomPrompt(true)}
                    className="px-4 py-2 bg-gray-300 dark:bg-gray-600 text-gray-900 dark:text-white rounded-lg font-medium transition-colors"
                  >
                    Custom Prompt
                  </button>
                </div>
                {summaryError && (
                  <div className="p-3 rounded-lg bg-red-50 dark:bg-red-900/20 border border-red-200 dark:border-red-800 text-sm text-red-800 dark:text-red-300 flex items-start gap-2">
                    <span className="flex-1 break-words min-w-0">{summaryError}</span>
                    <button onClick={() => setSummaryError(null)} className="shrink-0" title="Dismiss">
                      <X className="w-4 h-4" />
                    </button>
                  </div>
                )}
              </div>
            </div>

            <div className="bg-white dark:bg-gray-800 rounded-lg p-6 border border-gray-200 dark:border-gray-700">
              <h3 className="text-lg font-bold text-gray-900 dark:text-white mb-4">Chat</h3>
              <ChatPanel
                transcriptionId={transcription.id}
                transcriptionNames={{ [transcription.id]: transcription.title || transcription.original_filename }}
                transcription={transcription}
                summaryOptions={summaries
                  .filter((s) => s.status === 'completed' && s.content)
                  .map((s) => ({
                    id: s.id,
                    label: `${s.template_id ? templateNameById.get(s.template_id) ?? 'Summary' : 'Custom prompt'} · ${format(parseServerDate(s.created_at), 'MMM d, HH:mm')}`,
                  }))}
              />
            </div>
          </>
        )}
      </div>

      {/* Share modal */}
      {transcription && (
        <ShareModal
          isOpen={showShareModal}
          onClose={() => setShowShareModal(false)}
          resourceType="transcription"
          resourceId={transcription.id}
          resourceName={transcription.title || transcription.original_filename}
        />
      )}
    </Layout>
  );
}
