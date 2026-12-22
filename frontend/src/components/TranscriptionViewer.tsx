import { useState, useRef, useEffect, useMemo, memo } from 'react';
import { Copy, Check, Pencil, ArrowRightLeft, X, Search, Replace, GitMerge, Scissors, UserCheck, AlertTriangle, ChevronUp, ChevronDown, Undo2, Redo2, BookA } from 'lucide-react';
import { Transcription, TranscriptionSegment } from '@/types';
import { FALLBACK_COLOR, getSpeakerColorByIndex } from '@/utils/speakerColors';

interface TranscriptionViewerProps {
  transcription: Transcription;
  onSpeakerUpdate?: (speakerId: string, newName: string) => void;
  /** Reassign a segment; `newSpeakerName` is set when `newSpeaker` is a label created on the fly */
  onSegmentReassign?: (segmentIndex: number, newSpeaker: string, newSpeakerName?: string) => void;
  /** Merge every segment of `source` into speaker `target` */
  onSpeakerMerge?: (source: string, target: string) => void;
  /**
   * Split a segment before whitespace token `wordIndex`. Exact with word
   * timestamps, interpolated otherwise. The second half goes to `newSpeaker`
   * when given (`newSpeakerName` when that label is created on the fly).
   */
  onSegmentSplit?: (segmentIndex: number, wordIndex: number, newSpeaker?: string, newSpeakerName?: string) => void;
  /** Confirm / reject an automatic voice-fingerprint identification */
  onMatchDecision?: (speakerLabel: string, action: 'confirm' | 'reject', enroll: boolean) => void;
  /** Whether "confirm + enrol voice" is possible (audio still available) */
  canEnroll?: boolean;
  /** Called when user edits a segment's text to fix a mis-transcription */
  onSegmentTextUpdate?: (segmentIndex: number, newText: string) => void | Promise<void>;
  /** Called when user performs find-and-replace across all segments */
  onFindReplace?: (find: string, replace: string, caseSensitive: boolean) => void | Promise<void>;
  /** Set the text of several segments at once (undo / redo of an edit or a replace) */
  onSegmentTextsRestore?: (updates: { segment_index: number; text: string }[]) => void | Promise<void>;
  /** Save the current find → replace pair as a vocabulary term ("heard as" → correct spelling) */
  onAddToVocabulary?: (heardAs: string, term: string) => void;
  /** Current audio playback time in seconds — used for highlight sync */
  currentTime?: number;
  /** Called when user clicks a segment timestamp to seek */
  onSeek?: (time: number) => void;
}

/** Below this alignment confidence a segment is flagged for review. */
const LOW_CONFIDENCE = 0.5;

/** Sentinel value of the "+ New speaker…" option in speaker dropdowns. */
const NEW_SPEAKER = '__new__';

/** Whitespace tokens of a segment, matching the backend's `text.split()`. */
const segmentTokens = (segment: TranscriptionSegment): string[] =>
  segment.words && segment.words.length > 0
    ? segment.words.map((w) => w.word)
    : (segment.text || '').trim().split(/\s+/).filter(Boolean);

const formatTimestamp = (seconds: number) => {
  const mins = Math.floor(seconds / 60);
  const secs = Math.floor(seconds % 60);
  return `${mins}:${secs.toString().padStart(2, '0')}`;
};

/**
 * Word-by-word text of a segment with the karaoke highlight. Memoized so that
 * playback ticks and keystrokes elsewhere only re-render the active segment:
 * `activeTime` is undefined for every other segment, so their props never change.
 */
const SegmentWords = memo(function SegmentWords({
  words,
  activeTime,
}: {
  words: NonNullable<TranscriptionSegment['words']>;
  activeTime?: number;
}) {
  return (
    <>
      {words.map((w, wi) => {
        const current = activeTime !== undefined && activeTime >= w.start && activeTime < w.end;
        const lowScore = w.score !== undefined && w.score !== null && w.score < 0.3;
        return (
          <span key={wi}>
            {wi > 0 && ' '}
            <span
              className={`rounded transition-colors ${
                current ? 'bg-primary-200 dark:bg-primary-700/70 text-gray-900 dark:text-white' : ''
              } ${lowScore ? 'underline decoration-dotted decoration-amber-500/70' : ''}`}
              title={`${formatTimestamp(w.start)}${lowScore ? ' · not aligned' : ''}`}
            >
              {w.word}
            </span>
          </span>
        );
      })}
    </>
  );
});

/** One occurrence of the search text inside a segment. */
interface TextMatch {
  segment: number;
  offset: number;
  length: number;
}

/** Texts of some segments before an edit, so it can be undone (and redone). */
/** Words the user selected in a segment */
interface PickedWords {
  segment: number;
  text: string;
  /** Where the selection starts in what the segment shows */
  offset: number;
  /** Where to put the box, in the window */
  top: number;
  left: number;
}

interface TextEdit {
  label: string;
  changes: { segment_index: number; text: string }[];
  /** Segment count when the edit was made: split/merge shifts indices, so stale entries are dropped */
  segmentCount: number;
}

const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

export function TranscriptionViewer({ transcription, onSpeakerUpdate, onSegmentReassign, onSpeakerMerge, onSegmentSplit, onMatchDecision, canEnroll, onSegmentTextUpdate, onFindReplace, onSegmentTextsRestore, onAddToVocabulary, currentTime, onSeek }: TranscriptionViewerProps) {
  const [copied, setCopied] = useState(false);
  const [editingSpeaker, setEditingSpeaker] = useState<string | null>(null);
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  /** Set once an inline edit is saved or cancelled, so the blur that follows does not save it again. */
  const editDoneRef = useRef(false);
  const editInputRef = useRef<HTMLInputElement>(null);
  const [reassigningIndex, setReassigningIndex] = useState<number | null>(null);
  const [mergingIndex, setMergingIndex] = useState<number | null>(null);
  const [splittingIndex, setSplittingIndex] = useState<number | null>(null);
  /** Speaker for the second half of a split: '' keeps the current one, or a label, or NEW_SPEAKER */
  const [splitTarget, setSplitTarget] = useState<string>('');
  const [splitNewName, setSplitNewName] = useState('');
  /** Segment whose speaker is being reassigned to a speaker created on the fly */
  const [newSpeakerIndex, setNewSpeakerIndex] = useState<number | null>(null);
  const [newSpeakerName, setNewSpeakerName] = useState('');
  const [editingTextIndex, setEditingTextIndex] = useState<number | null>(null);
  const textEditDoneRef = useRef(false);
  const editTextRef = useRef<HTMLTextAreaElement>(null);
  const activeSegmentRef = useRef<HTMLDivElement>(null);
  const scrollContainerRef = useRef<HTMLDivElement>(null);
  const userScrolledRef = useRef(false);
  const lastActiveIndexRef = useRef<number>(-1);

  // Find & Replace state
  const [showFindReplace, setShowFindReplace] = useState(false);
  const [findText, setFindText] = useState('');
  const [replaceText, setReplaceText] = useState('');
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [findReplaceStatus, setFindReplaceStatus] = useState<string | null>(null);
  const [currentMatch, setCurrentMatch] = useState(0);
  const [isReplacing, setIsReplacing] = useState(false);
  const findInputRef = useRef<HTMLInputElement>(null);
  const currentMatchRef = useRef<HTMLElement>(null);

  // Words selected with the mouse in a segment, to replace them (and remember the correction)
  const [picked, setPicked] = useState<PickedWords | null>(null);
  const [pickReplace, setPickReplace] = useState('');
  const [pickEverywhere, setPickEverywhere] = useState(false);
  const [pickRemember, setPickRemember] = useState(false);
  const [pickBusy, setPickBusy] = useState(false);
  const [pickError, setPickError] = useState<string | null>(null);
  const pickRef = useRef<HTMLDivElement>(null);
  // A click edits the segment, unless it turns out to be the first of a double click
  const clickTimerRef = useRef<number | null>(null);

  // Undo / redo of text edits (single edit, replace one, replace all)
  const [undoStack, setUndoStack] = useState<TextEdit[]>([]);
  const [redoStack, setRedoStack] = useState<TextEdit[]>([]);
  const [isRestoring, setIsRestoring] = useState(false);

  // Build a deterministic sorted speaker list → index map
  const speakerIndexMap = useMemo(() => {
    const uniqueSpeakers = new Set<string>();
    for (const seg of transcription.segments) {
      if (seg.speaker) uniqueSpeakers.add(seg.speaker);
    }
    const sorted = Array.from(uniqueSpeakers).sort();
    const map = new Map<string, number>();
    sorted.forEach((spk, i) => map.set(spk, i));
    return map;
  }, [transcription.segments]);

  // Sorted list of unique speaker IDs for the reassign dropdown
  const sortedSpeakers = useMemo(() => {
    return Array.from(speakerIndexMap.keys()).sort();
  }, [speakerIndexMap]);

  // First segment index for each speaker: identification badges are shown
  // there only, so a 40-turn speaker doesn't get 40 confirm buttons.
  const firstIndexBySpeaker = useMemo(() => {
    const map = new Map<string, number>();
    transcription.segments.forEach((seg, i) => {
      if (seg.speaker && !map.has(seg.speaker)) map.set(seg.speaker, i);
    });
    return map;
  }, [transcription.segments]);

  // Compute the active segment based on playback time
  const activeSegmentIndex = useMemo(() => {
    if (currentTime === undefined || currentTime < 0) return -1;
    for (let i = transcription.segments.length - 1; i >= 0; i--) {
      if (currentTime >= transcription.segments[i].start) return i;
    }
    return -1;
  }, [currentTime, transcription.segments]);

  // Auto-scroll to active segment when it changes (unless user scrolled manually)
  useEffect(() => {
    if (activeSegmentIndex < 0 || activeSegmentIndex === lastActiveIndexRef.current) return;
    lastActiveIndexRef.current = activeSegmentIndex;
    if (!userScrolledRef.current && activeSegmentRef.current && scrollContainerRef.current) {
      activeSegmentRef.current.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    }
  }, [activeSegmentIndex]);

  // Detect user scroll to pause auto-scroll
  useEffect(() => {
    const container = scrollContainerRef.current;
    if (!container || currentTime === undefined) return;
    let timeout: ReturnType<typeof setTimeout>;
    const handleScroll = () => {
      userScrolledRef.current = true;
      clearTimeout(timeout);
      // Resume auto-scroll after 4s of no user scrolling
      timeout = setTimeout(() => { userScrolledRef.current = false; }, 4000);
    };
    container.addEventListener('scroll', handleScroll, { passive: true });
    return () => {
      container.removeEventListener('scroll', handleScroll);
      clearTimeout(timeout);
    };
  }, [currentTime !== undefined]);

  // Focus the input when entering edit mode, without scrolling
  useEffect(() => {
    if (editingIndex !== null && editInputRef.current) {
      editInputRef.current.focus({ preventScroll: true });
      editInputRef.current.select();
    }
  }, [editingIndex]);

  // Auto-focus and auto-resize the text editing textarea
  useEffect(() => {
    if (editingTextIndex !== null && editTextRef.current) {
      editTextRef.current.focus({ preventScroll: true });
      editTextRef.current.select();
      editTextRef.current.style.height = 'auto';
      editTextRef.current.style.height = editTextRef.current.scrollHeight + 'px';
    }
  }, [editingTextIndex]);

  const copyToClipboard = () => {
    navigator.clipboard.writeText(transcription.text);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  const getSpeakerColor = (speaker: string | undefined) => {
    if (!speaker) return FALLBACK_COLOR;
    const idx = speakerIndexMap.get(speaker);
    if (idx === undefined) return FALLBACK_COLOR;
    return getSpeakerColorByIndex(idx);
  };

  const getSpeakerName = (speaker: string | undefined) => {
    if (!speaker) return 'Unknown';
    return transcription.speakers[speaker] || speaker;
  };

  /** First SPEAKER_NN label not used by the transcript (segments or names map). */
  const nextSpeakerLabel = () => {
    const taken = new Set<string>([...Object.keys(transcription.speakers || {}), ...sortedSpeakers]);
    for (let i = 0; ; i++) {
      const label = `SPEAKER_${String(i).padStart(2, '0')}`;
      if (!taken.has(label)) return label;
    }
  };

  const startNewSpeaker = (idx: number) => {
    setReassigningIndex(null);
    setNewSpeakerIndex(idx);
    setNewSpeakerName('');
  };

  const cancelNewSpeaker = () => {
    setNewSpeakerIndex(null);
    setNewSpeakerName('');
  };

  const commitNewSpeaker = (idx: number) => {
    if (onSegmentReassign) {
      onSegmentReassign(idx, nextSpeakerLabel(), newSpeakerName.trim() || undefined);
    }
    cancelNewSpeaker();
  };

  const startSplit = (idx: number) => {
    setSplittingIndex(idx);
    setSplitTarget('');
    setSplitNewName('');
  };

  const cancelSplit = () => {
    setSplittingIndex(null);
    setSplitTarget('');
    setSplitNewName('');
  };

  const commitSplit = (idx: number, wordIndex: number) => {
    if (onSegmentSplit) {
      if (splitTarget === NEW_SPEAKER) {
        onSegmentSplit(idx, wordIndex, nextSpeakerLabel(), splitNewName.trim() || undefined);
      } else if (splitTarget) {
        onSegmentSplit(idx, wordIndex, splitTarget);
      } else {
        onSegmentSplit(idx, wordIndex);
      }
    }
    cancelSplit();
  };

  const isDarkMode = () => {
    return document.documentElement.classList.contains('dark');
  };

  /**
   * Render segment text word by word (karaoke highlight, split targets).
   * Segments without word timestamps are rendered from their whitespace
   * tokens so they can still be split (boundary interpolated server-side).
   */
  const renderWords = (segment: TranscriptionSegment, idx: number) => {
    const words = segment.words && segment.words.length > 0 ? segment.words : null;
    const tokens = words ? words.map((w) => w.word) : segmentTokens(segment);
    const isActive = idx === activeSegmentIndex;
    const splitting = splittingIndex === idx;
    return (
      <>
        {tokens.map((tok, wi) => {
          const w = words ? words[wi] : null;
          const current =
            !!w && isActive && currentTime !== undefined && currentTime >= w.start && currentTime < w.end;
          const lowScore = !!w && w.score !== undefined && w.score !== null && w.score < 0.3;
          return (
            <span key={wi}>
              {wi > 0 && ' '}
              <span
                className={`rounded transition-colors ${
                  current ? 'bg-primary-200 dark:bg-primary-700/70 text-gray-900 dark:text-white' : ''
                } ${splitting && wi > 0 ? 'cursor-col-resize hover:bg-amber-200 dark:hover:bg-amber-700/60' : ''} ${
                  lowScore ? 'underline decoration-dotted decoration-amber-500/70' : ''
                }`}
                title={
                  splitting && wi > 0
                    ? `Split the segment before this word${w ? '' : ' (time estimated: no word timestamps)'}`
                    : w
                      ? `${formatTimestamp(w.start)}${lowScore ? ' · not aligned' : ''}`
                      : undefined
                }
                onClick={(e) => {
                  if (splitting && wi > 0 && onSegmentSplit) {
                    e.stopPropagation();
                    commitSplit(idx, wi);
                  }
                }}
              >
                {tok}
              </span>
            </span>
          );
        })}
      </>
    );
  };

  // --- Inline speaker editing handlers ---
  const startEditing = (speakerId: string, segmentIndex: number) => {
    if (!onSpeakerUpdate) return;
    setEditingSpeaker(speakerId);
    setEditingIndex(segmentIndex);
    editDoneRef.current = false;
  };

  // Inline inputs are uncontrolled: a keystroke must not re-render the whole transcript
  const saveEdit = () => {
    if (editDoneRef.current) return;
    editDoneRef.current = true;
    const value = editInputRef.current?.value.trim() ?? '';
    if (editingSpeaker && onSpeakerUpdate && value) {
      onSpeakerUpdate(editingSpeaker, value);
    }
    setEditingSpeaker(null);
    setEditingIndex(null);
  };

  const cancelEdit = () => {
    editDoneRef.current = true;
    setEditingSpeaker(null);
    setEditingIndex(null);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      saveEdit();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      cancelEdit();
    }
  };

  // --- Inline segment text editing handlers ---
  const startTextEditing = (segmentIndex: number) => {
    if (!onSegmentTextUpdate) return;
    setEditingTextIndex(segmentIndex);
    textEditDoneRef.current = false;
  };

  const saveTextEdit = () => {
    if (textEditDoneRef.current) return;
    textEditDoneRef.current = true;
    const value = editTextRef.current?.value.trim() ?? '';
    if (editingTextIndex !== null && onSegmentTextUpdate && value) {
      const originalText = transcription.segments[editingTextIndex].text;
      if (value !== originalText.trim()) {
        recordEdit('Edit text', [editingTextIndex]);
        onSegmentTextUpdate(editingTextIndex, value);
      }
    }
    setEditingTextIndex(null);
  };

  const cancelTextEdit = () => {
    textEditDoneRef.current = true;
    setEditingTextIndex(null);
  };

  // --- Replace the words selected in a segment ---
  const cancelPendingEdit = () => {
    if (clickTimerRef.current !== null) {
      window.clearTimeout(clickTimerRef.current);
      clickTimerRef.current = null;
    }
  };

  /** A plain click edits the segment; a selection (drag or double click) offers to replace the words. */
  const handleSegmentClick = (segmentIndex: number) => {
    if (splittingIndex === segmentIndex || !onSegmentTextUpdate) return;
    if (window.getSelection()?.toString().trim()) return;
    cancelPendingEdit();
    clickTimerRef.current = window.setTimeout(() => {
      clickTimerRef.current = null;
      startTextEditing(segmentIndex);
    }, 230);
  };

  const handleSegmentMouseUp = (segmentIndex: number, paragraph: HTMLElement) => {
    if (!onSegmentTextUpdate || splittingIndex === segmentIndex) return;
    const selection = window.getSelection();
    const text = selection?.toString().replace(/\s+/g, ' ').trim() ?? '';
    if (!selection || selection.rangeCount === 0 || !text || text.length > 80) return;
    const range = selection.getRangeAt(0);
    if (!paragraph.contains(range.startContainer) || !paragraph.contains(range.endContainer)) return;
    cancelPendingEdit();
    const before = document.createRange();
    before.selectNodeContents(paragraph);
    before.setEnd(range.startContainer, range.startOffset);
    const box = range.getBoundingClientRect();
    setPicked({
      segment: segmentIndex,
      text,
      offset: before.toString().length,
      top: box.bottom + 6,
      left: Math.max(8, Math.min(box.left, window.innerWidth - 336)),
    });
    setPickReplace(text);
    setPickEverywhere(false);
    setPickRemember(false);
    setPickError(null);
  };

  const closePick = () => {
    setPicked(null);
    setPickBusy(false);
  };

  /** Segments that hold the picked words (any case), as find and replace counts them. */
  const pickMatches = useMemo(() => {
    if (!picked) return [] as number[];
    const pattern = new RegExp(escapeRegExp(picked.text), 'gi');
    const found: number[] = [];
    transcription.segments.forEach((seg, i) => {
      for (const _ of (seg.text || '').matchAll(pattern)) found.push(i);
    });
    return found;
  }, [picked, transcription.segments]);

  const applyPick = async () => {
    const replacement = pickReplace.trim();
    if (!picked || !onSegmentTextUpdate || !replacement || replacement === picked.text || pickBusy) return;
    const segmentText = transcription.segments[picked.segment]?.text ?? '';
    setPickBusy(true);
    setPickError(null);
    try {
      if (pickEverywhere && onFindReplace) {
        recordEdit('Replace all', Array.from(new Set(pickMatches)));
        await onFindReplace(picked.text, replacement, false);
      } else {
        // The occurrence that was selected: the one nearest to where the selection started
        const pattern = new RegExp(escapeRegExp(picked.text), 'gi');
        let at = -1;
        for (const match of segmentText.matchAll(pattern)) {
          if (at === -1 || Math.abs(match.index! - picked.offset) < Math.abs(at - picked.offset)) at = match.index!;
        }
        if (at === -1) throw new Error('These words are no longer in the segment');
        recordEdit('Replace', [picked.segment]);
        await onSegmentTextUpdate(
          picked.segment,
          segmentText.slice(0, at) + replacement + segmentText.slice(at + picked.text.length),
        );
      }
      if (pickRemember) onAddToVocabulary?.(picked.text, replacement);
      window.getSelection()?.removeAllRanges();
      closePick();
    } catch (err: any) {
      setPickError(err?.message || 'Could not replace');
      setPickBusy(false);
    }
  };

  // The box goes away with a click elsewhere, Escape, or when the transcript scrolls under it
  useEffect(() => {
    if (!picked) return;
    const onDown = (e: MouseEvent) => {
      if (pickRef.current && !pickRef.current.contains(e.target as Node)) closePick();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') closePick();
    };
    const onScroll = (e: Event) => {
      if (pickRef.current && e.target instanceof Node && pickRef.current.contains(e.target)) return;
      closePick();
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll, true);
    };
  }, [picked]);

  useEffect(() => cancelPendingEdit, []);

  const handleTextKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      saveTextEdit();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      cancelTextEdit();
    }
  };

  // --- Undo / redo ---
  const segmentCount = transcription.segments.length;
  const undoAvailable = undoStack.filter((e) => e.segmentCount === segmentCount);
  const redoAvailable = redoStack.filter((e) => e.segmentCount === segmentCount);

  /** Remember the current text of `indices` so the edit about to happen can be undone. */
  const recordEdit = (label: string, indices: number[]) => {
    const changes = indices.map((i) => ({ segment_index: i, text: transcription.segments[i].text }));
    setUndoStack((stack) => [...stack.filter((e) => e.segmentCount === segmentCount), { label, changes, segmentCount }].slice(-50));
    setRedoStack([]);
  };

  const applyHistory = async (from: 'undo' | 'redo') => {
    if (!onSegmentTextsRestore || isRestoring) return;
    const stack = from === 'undo' ? undoAvailable : redoAvailable;
    const entry = stack[stack.length - 1];
    if (!entry) return;
    // What the segments hold now, to allow going back the other way
    const reverse: TextEdit = {
      label: entry.label,
      changes: entry.changes.map((c) => ({ segment_index: c.segment_index, text: transcription.segments[c.segment_index].text })),
      segmentCount,
    };
    setIsRestoring(true);
    try {
      await onSegmentTextsRestore(entry.changes);
      if (from === 'undo') {
        setUndoStack((st) => st.filter((e) => e !== entry));
        setRedoStack((st) => [...st, reverse]);
      } else {
        setRedoStack((st) => st.filter((e) => e !== entry));
        setUndoStack((st) => [...st, reverse]);
      }
    } catch (err: any) {
      setFindReplaceStatus(err?.message || `Could not ${from}`);
      setTimeout(() => setFindReplaceStatus(null), 4000);
    } finally {
      setIsRestoring(false);
    }
  };

  // --- Find & Replace ---
  /** Every occurrence of the search text, in transcript order. */
  const matches = useMemo<TextMatch[]>(() => {
    if (!findText) return [];
    const found: TextMatch[] = [];
    const re = new RegExp(escapeRegExp(findText), caseSensitive ? 'g' : 'gi');
    transcription.segments.forEach((seg, i) => {
      const text = seg.text || '';
      let m: RegExpExecArray | null;
      while ((m = re.exec(text)) !== null) {
        found.push({ segment: i, offset: m.index, length: m[0].length });
        if (m[0].length === 0) re.lastIndex++;
      }
    });
    return found;
  }, [findText, caseSensitive, transcription.segments]);
  const matchCount = matches.length;

  // Keep the current match in range when the text or the matches change
  useEffect(() => {
    setCurrentMatch((c) => (matchCount === 0 ? 0 : Math.min(c, matchCount - 1)));
  }, [matchCount]);

  // Bring the current match into view
  useEffect(() => {
    if (showFindReplace && matchCount > 0 && currentMatchRef.current) {
      currentMatchRef.current.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    }
  }, [currentMatch, matchCount, showFindReplace]);

  useEffect(() => {
    if (showFindReplace) findInputRef.current?.focus();
  }, [showFindReplace]);

  const goToMatch = (delta: number) => {
    if (matchCount === 0) return;
    setCurrentMatch((c) => (c + delta + matchCount) % matchCount);
  };

  const flashStatus = (text: string) => {
    setFindReplaceStatus(text);
    setTimeout(() => setFindReplaceStatus(null), 3000);
  };

  /** Replace only the current occurrence (client-side splice, sent as a text edit). */
  const handleReplaceOne = async () => {
    const match = matches[currentMatch];
    if (!onSegmentTextUpdate || !match || isReplacing) return;
    const seg = transcription.segments[match.segment];
    const newText = seg.text.slice(0, match.offset) + replaceText + seg.text.slice(match.offset + match.length);
    setIsReplacing(true);
    try {
      recordEdit(`Replace "${findText}"`, [match.segment]);
      await onSegmentTextUpdate(match.segment, newText);
      // The next occurrence now sits at the same index (this one is gone),
      // unless the replacement itself contains the search text.
      const replacementMatches = new RegExp(escapeRegExp(findText), caseSensitive ? 'g' : 'gi').test(replaceText);
      setCurrentMatch((c) => (replacementMatches ? c + 1 : c));
      findInputRef.current?.focus();
    } catch (err: any) {
      flashStatus(err?.message || 'Replacement failed');
    } finally {
      setIsReplacing(false);
    }
  };

  const handleReplaceAll = async () => {
    if (!onFindReplace || !findText || matchCount === 0 || isReplacing) return;
    setFindReplaceStatus(null);
    setIsReplacing(true);
    try {
      const touched = Array.from(new Set(matches.map((m) => m.segment)));
      recordEdit(`Replace all "${findText}"`, touched);
      await onFindReplace(findText, replaceText, caseSensitive);
      flashStatus(`${matchCount} replacement${matchCount !== 1 ? 's' : ''} applied`);
    } catch (err: any) {
      flashStatus(err?.message || 'No matches found');
    } finally {
      setIsReplacing(false);
    }
  };

  const handleFindKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      goToMatch(e.shiftKey ? -1 : 1);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setShowFindReplace(false);
    }
  };

  const handleReplaceKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      // Enter replaces the current occurrence only; "Replace All" is a button on purpose.
      handleReplaceOne();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setShowFindReplace(false);
    }
  };

  /** Segment text with the search matches highlighted (current one in orange). */
  const renderHighlighted = (segment: TranscriptionSegment, idx: number) => {
    const text = segment.text || '';
    const own = matches.map((m, i) => ({ ...m, index: i })).filter((m) => m.segment === idx);
    if (own.length === 0) return text;
    const parts: React.ReactNode[] = [];
    let pos = 0;
    for (const m of own) {
      if (m.offset > pos) parts.push(text.slice(pos, m.offset));
      const isCurrent = m.index === currentMatch;
      parts.push(
        <mark
          key={m.index}
          ref={isCurrent ? currentMatchRef : undefined}
          className={`rounded px-0.5 ${
            isCurrent
              ? 'bg-orange-300 dark:bg-orange-500/70 text-gray-900 dark:text-white ring-2 ring-orange-400'
              : 'bg-yellow-200 dark:bg-yellow-500/40 text-gray-900 dark:text-white'
          }`}
        >
          {text.slice(m.offset, m.offset + m.length)}
        </mark>,
      );
      pos = m.offset + m.length;
    }
    if (pos < text.length) parts.push(text.slice(pos));
    return <>{parts}</>;
  };

  const searching = showFindReplace && findText.length > 0;

  return (
    <div className="bg-white dark:bg-gray-800 rounded-lg p-6 border border-gray-200 dark:border-gray-700">
      <div className="flex items-center justify-between mb-6">
        <h3 className="text-lg font-bold text-gray-900 dark:text-white">Transcript</h3>
        <div className="flex items-center gap-2">
          {onSegmentTextsRestore && (undoAvailable.length > 0 || redoAvailable.length > 0) && (
            <div className="flex items-center gap-1">
              <button
                onClick={() => applyHistory('undo')}
                disabled={undoAvailable.length === 0 || isRestoring}
                className="p-2 rounded-lg bg-gray-200 dark:bg-gray-700 text-gray-900 dark:text-white hover:bg-gray-300 dark:hover:bg-gray-600 disabled:opacity-40 transition-colors"
                title={undoAvailable.length > 0 ? `Undo: ${undoAvailable[undoAvailable.length - 1].label}` : 'Nothing to undo'}
              >
                <Undo2 className="w-4 h-4" />
              </button>
              <button
                onClick={() => applyHistory('redo')}
                disabled={redoAvailable.length === 0 || isRestoring}
                className="p-2 rounded-lg bg-gray-200 dark:bg-gray-700 text-gray-900 dark:text-white hover:bg-gray-300 dark:hover:bg-gray-600 disabled:opacity-40 transition-colors"
                title={redoAvailable.length > 0 ? `Redo: ${redoAvailable[redoAvailable.length - 1].label}` : 'Nothing to redo'}
              >
                <Redo2 className="w-4 h-4" />
              </button>
            </div>
          )}
          {onFindReplace && (
            <button
              onClick={() => {
                if (!showFindReplace) {
                  // Text selected in the transcript becomes the search text.
                  const selection = window.getSelection();
                  const selected = selection?.toString().trim();
                  if (selected && !selected.includes('\n') && scrollContainerRef.current?.contains(selection!.anchorNode)) {
                    setFindText(selected);
                    setCurrentMatch(0);
                  }
                }
                setShowFindReplace(!showFindReplace);
              }}
              className={`flex items-center gap-2 px-3 py-2 rounded-lg transition-colors ${
                showFindReplace
                  ? 'bg-blue-100 dark:bg-blue-900/40 text-blue-700 dark:text-blue-300'
                  : 'bg-gray-200 dark:bg-gray-700 text-gray-900 dark:text-white hover:bg-gray-300 dark:hover:bg-gray-600'
              }`}
              title="Find & Replace (select a word in the transcript first to search for it)"
            >
              <Search className="w-4 h-4" />
              <span className="hidden sm:inline">Find &amp; Replace</span>
            </button>
          )}
          <button
            onClick={copyToClipboard}
            className="flex items-center gap-2 px-3 py-2 bg-gray-200 dark:bg-gray-700 text-gray-900 dark:text-white rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors"
            title={copied ? 'Copied!' : 'Copy all'}
          >
            {copied ? (
              <>
                <Check className="w-4 h-4" />
                <span className="hidden sm:inline">Copied</span>
              </>
            ) : (
              <>
                <Copy className="w-4 h-4" />
                <span className="hidden sm:inline">Copy All</span>
              </>
            )}
          </button>
        </div>
      </div>

      {/* Find & Replace bar */}
      {showFindReplace && onFindReplace && (
        <div className="mb-4 p-3 bg-gray-50 dark:bg-gray-700/50 rounded-lg border border-gray-200 dark:border-gray-600">
          <div className="flex flex-col sm:flex-row gap-2">
            <div className="flex-1 flex items-center gap-1">
              <div className="flex-1 relative">
                <Search className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-gray-400" />
                <input
                  ref={findInputRef}
                  type="text"
                  value={findText}
                  onChange={(e) => { setFindText(e.target.value); setCurrentMatch(0); }}
                  placeholder="Find..."
                  className="w-full pl-8 pr-3 py-1.5 text-sm bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded focus:outline-none focus:ring-2 focus:ring-blue-500/50"
                  onKeyDown={handleFindKeyDown}
                  title="Enter: next match, Shift+Enter: previous"
                />
              </div>
              <button
                type="button"
                onClick={() => goToMatch(-1)}
                disabled={matchCount === 0}
                className="p-1.5 rounded text-gray-600 dark:text-gray-300 hover:bg-gray-200 dark:hover:bg-gray-600 disabled:opacity-40"
                title="Previous match (Shift+Enter)"
              >
                <ChevronUp className="w-4 h-4" />
              </button>
              <button
                type="button"
                onClick={() => goToMatch(1)}
                disabled={matchCount === 0}
                className="p-1.5 rounded text-gray-600 dark:text-gray-300 hover:bg-gray-200 dark:hover:bg-gray-600 disabled:opacity-40"
                title="Next match (Enter)"
              >
                <ChevronDown className="w-4 h-4" />
              </button>
            </div>
            <div className="flex-1 relative">
              <Replace className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-gray-400" />
              <input
                type="text"
                value={replaceText}
                onChange={(e) => setReplaceText(e.target.value)}
                placeholder="Replace with..."
                className="w-full pl-8 pr-3 py-1.5 text-sm bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded focus:outline-none focus:ring-2 focus:ring-blue-500/50"
                onKeyDown={handleReplaceKeyDown}
                title="Enter: replace the current match"
              />
            </div>
            <div className="flex items-center gap-2">
              <label className="flex items-center gap-1.5 text-xs text-gray-600 dark:text-gray-400 cursor-pointer select-none" title="When checked, matching is case-sensitive (e.g. 'Hello' won't match 'hello')">
                <input
                  type="checkbox"
                  checked={caseSensitive}
                  onChange={(e) => setCaseSensitive(e.target.checked)}
                  className="rounded border-gray-300 dark:border-gray-600"
                />
                Match case
              </label>
              {onSegmentTextUpdate && (
                <button
                  onClick={handleReplaceOne}
                  disabled={matchCount === 0 || isReplacing}
                  className="px-3 py-1.5 text-sm bg-gray-200 dark:bg-gray-600 hover:bg-gray-300 dark:hover:bg-gray-500 disabled:opacity-40 text-gray-900 dark:text-white rounded font-medium transition-colors whitespace-nowrap"
                  title={replaceText ? 'Replace the current match only' : 'Delete the current match (the replacement is empty)'}
                >
                  Replace
                </button>
              )}
              <button
                onClick={handleReplaceAll}
                disabled={matchCount === 0 || isReplacing}
                className="px-3 py-1.5 text-sm bg-blue-600 hover:bg-blue-700 disabled:opacity-40 text-white rounded font-medium transition-colors whitespace-nowrap"
                title={replaceText ? `Replace every match (${matchCount})` : `Delete every match (${matchCount}); the replacement is empty`}
              >
                Replace All
              </button>
              {onAddToVocabulary && (
                <button
                  onClick={() => onAddToVocabulary(findText.trim(), replaceText.trim())}
                  disabled={!findText.trim() || !replaceText.trim()}
                  className="p-1.5 rounded text-gray-600 dark:text-gray-300 hover:bg-gray-200 dark:hover:bg-gray-600 disabled:opacity-40"
                  title="Add to vocabulary: summaries and chat will use the replacement spelling"
                >
                  <BookA className="w-4 h-4" />
                </button>
              )}
            </div>
          </div>
          <div className="mt-2 flex items-center gap-2 text-xs">
            {findText && (
              <span className={`${matchCount > 0 ? 'text-blue-600 dark:text-blue-400' : 'text-gray-400'}`}>
                {matchCount > 0 ? `${currentMatch + 1} of ${matchCount} match${matchCount !== 1 ? 'es' : ''}` : 'No match'}
              </span>
            )}
            {findReplaceStatus && (
              <span className={`${/applied/.test(findReplaceStatus) ? 'text-green-600 dark:text-green-400' : 'text-amber-600 dark:text-amber-400'}`}>
                {findReplaceStatus}
              </span>
            )}
            {onSegmentTextsRestore && (
              <span className="text-gray-400 dark:text-gray-500">Changes can be undone with the arrows above.</span>
            )}
          </div>
        </div>
      )}

      <div ref={scrollContainerRef} className="space-y-3 max-h-96 overflow-y-auto scroll-smooth">
        {transcription.segments.map((segment, idx) => {
          const color = getSpeakerColor(segment.speaker);
          const isEditing = editingIndex === idx;
          const isActive = idx === activeSegmentIndex;

          return (
            <div
              key={idx}
              data-segment-index={idx}
              ref={isActive ? activeSegmentRef : undefined}
              className={`group flex gap-3 rounded-md px-3 py-2 transition-all duration-300 ${
                isActive ? 'ring-2 ring-primary-400 dark:ring-primary-500 ring-offset-1 dark:ring-offset-gray-800 shadow-sm' : ''
              }`}
              style={{
                borderLeft: `4px solid ${color.border}`,
                backgroundColor: isActive
                  ? (isDarkMode() ? 'rgba(59,130,246,0.15)' : 'rgba(59,130,246,0.10)')
                  : (isDarkMode() ? color.bgDark : color.bgLight),
              }}
            >
              <div
                className={`text-xs flex-shrink-0 w-12 pt-1 ${
                  onSeek ? 'cursor-pointer hover:text-primary-600 dark:hover:text-primary-400' : ''
                } ${isActive ? 'text-primary-600 dark:text-primary-400 font-semibold' : 'text-gray-500 dark:text-gray-400'}`}
                onClick={() => onSeek?.(segment.start)}
                title={onSeek ? 'Click to jump here' : undefined}
              >
                {formatTimestamp(segment.start)}
              </div>
              <div className="flex-1">
                {isEditing ? (
                  <input
                    ref={editInputRef}
                    type="text"
                    defaultValue={getSpeakerName(segment.speaker)}
                    onBlur={saveEdit}
                    onKeyDown={handleKeyDown}
                    className={`inline-block px-2 py-1 rounded text-xs font-semibold mb-1 border-2 border-blue-500 outline-none ${color.badge}`}
                    style={{ minWidth: '80px', maxWidth: '200px' }}
                  />
                ) : reassigningIndex === idx ? (
                  <div className="inline-flex items-center gap-1 mb-1">
                    <select
                      autoFocus
                      className="px-2 py-1 rounded text-xs font-semibold bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 focus:outline-none focus:ring-2 focus:ring-blue-500"
                      defaultValue={segment.speaker || ''}
                      onChange={(e) => {
                        const newSpeaker = e.target.value;
                        if (newSpeaker === NEW_SPEAKER) {
                          startNewSpeaker(idx);
                          return;
                        }
                        if (newSpeaker && newSpeaker !== segment.speaker && onSegmentReassign) {
                          onSegmentReassign(idx, newSpeaker);
                        }
                        setReassigningIndex(null);
                      }}
                      onBlur={() => setReassigningIndex(null)}
                    >
                      {sortedSpeakers.map((spk) => (
                        <option key={spk} value={spk}>
                          {getSpeakerName(spk)}
                        </option>
                      ))}
                      <option value={NEW_SPEAKER}>+ New speaker…</option>
                    </select>
                    <button
                      onClick={() => setReassigningIndex(null)}
                      className="p-0.5 text-gray-400 hover:text-gray-600 dark:hover:text-gray-300"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </div>
                ) : newSpeakerIndex === idx ? (
                  <div className="inline-flex items-center gap-1 mb-1">
                    <input
                      autoFocus
                      type="text"
                      value={newSpeakerName}
                      placeholder="New speaker name"
                      onChange={(e) => setNewSpeakerName(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') { e.preventDefault(); commitNewSpeaker(idx); }
                        if (e.key === 'Escape') cancelNewSpeaker();
                      }}
                      className="px-2 py-1 rounded text-xs font-semibold bg-white dark:bg-gray-700 text-gray-900 dark:text-white border-2 border-blue-500 outline-none"
                      style={{ minWidth: '120px', maxWidth: '200px' }}
                    />
                    <button
                      onClick={() => commitNewSpeaker(idx)}
                      className="p-0.5 text-green-600 hover:text-green-700 dark:text-green-400"
                      title="Create this speaker and assign the segment to them"
                    >
                      <Check className="w-3 h-3" />
                    </button>
                    <button
                      onClick={cancelNewSpeaker}
                      className="p-0.5 text-gray-400 hover:text-gray-600 dark:hover:text-gray-300"
                      title="Cancel"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </div>
                ) : (
                  <div className="inline-flex items-center gap-1 mb-1">
                    <div
                      className={`inline-flex items-center gap-1 px-2 py-1 rounded text-xs font-semibold ${color.badge} ${
                        onSpeakerUpdate ? 'cursor-pointer group/badge hover:ring-2 hover:ring-blue-400 hover:ring-offset-1 dark:hover:ring-offset-gray-800' : ''
                      }`}
                      onClick={() => segment.speaker && startEditing(segment.speaker, idx)}
                      title={onSpeakerUpdate ? 'Click to rename speaker' : undefined}
                    >
                      {getSpeakerName(segment.speaker)}
                      {onSpeakerUpdate && (
                        <Pencil className="w-3 h-3 opacity-0 group-hover/badge:opacity-60 transition-opacity" />
                      )}
                    </div>
                    {onSegmentReassign && (
                      <button
                        onClick={() => setReassigningIndex(idx)}
                        className="p-1 text-gray-400 hover:text-blue-500 dark:hover:text-blue-400 opacity-0 group-hover:opacity-100 transition-all rounded hover:bg-gray-100 dark:hover:bg-gray-700"
                        title="Reassign this segment to another speaker"
                      >
                        <ArrowRightLeft className="w-3 h-3" />
                      </button>
                    )}
                    {onSpeakerMerge && sortedSpeakers.length > 1 && segment.speaker && (
                      mergingIndex === idx ? (
                        <select
                          autoFocus
                          className="px-2 py-1 rounded text-xs bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-amber-400 focus:outline-none"
                          defaultValue=""
                          onChange={(e) => {
                            const target = e.target.value;
                            if (target && segment.speaker && target !== segment.speaker) {
                              onSpeakerMerge(segment.speaker, target);
                            }
                            setMergingIndex(null);
                          }}
                          onBlur={() => setMergingIndex(null)}
                        >
                          <option value="" disabled>
                            Merge {getSpeakerName(segment.speaker)} into…
                          </option>
                          {sortedSpeakers.filter((spk) => spk !== segment.speaker).map((spk) => (
                            <option key={spk} value={spk}>
                              {getSpeakerName(spk)}
                            </option>
                          ))}
                        </select>
                      ) : (
                        <button
                          onClick={() => setMergingIndex(idx)}
                          className="p-1 text-gray-400 hover:text-amber-600 dark:hover:text-amber-400 opacity-0 group-hover:opacity-100 transition-all rounded hover:bg-gray-100 dark:hover:bg-gray-700"
                          title="This speaker is the same person as… (merge all their segments)"
                        >
                          <GitMerge className="w-3 h-3" />
                        </button>
                      )
                    )}
                    {onSegmentSplit && segmentTokens(segment).length > 1 && (
                      <button
                        onClick={() => (splittingIndex === idx ? cancelSplit() : startSplit(idx))}
                        className={`p-1 transition-all rounded hover:bg-gray-100 dark:hover:bg-gray-700 ${
                          splittingIndex === idx
                            ? 'text-amber-600 dark:text-amber-400 opacity-100'
                            : 'text-gray-400 hover:text-amber-600 dark:hover:text-amber-400 opacity-0 group-hover:opacity-100'
                        }`}
                        title={
                          splittingIndex === idx
                            ? 'Cancel split'
                            : segment.words && segment.words.length > 1
                              ? 'Split this segment at a word'
                              : 'Split this segment at a word (no word timestamps: boundary time is estimated)'
                        }
                      >
                        <Scissors className="w-3 h-3" />
                      </button>
                    )}
                    {onSegmentSplit && splittingIndex === idx && (
                      <span className="inline-flex items-center gap-1 ml-1 text-[11px] text-gray-500 dark:text-gray-400">
                        <span>2nd part →</span>
                        <select
                          value={splitTarget}
                          onChange={(e) => setSplitTarget(e.target.value)}
                          className="px-1 py-0.5 rounded text-[11px] bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-amber-400 focus:outline-none"
                          title="Speaker of the part after the cut"
                        >
                          <option value="">{getSpeakerName(segment.speaker)} (keep)</option>
                          {sortedSpeakers.filter((spk) => spk !== segment.speaker).map((spk) => (
                            <option key={spk} value={spk}>
                              {getSpeakerName(spk)}
                            </option>
                          ))}
                          <option value={NEW_SPEAKER}>+ New speaker…</option>
                        </select>
                        {splitTarget === NEW_SPEAKER && (
                          <input
                            autoFocus
                            type="text"
                            value={splitNewName}
                            placeholder="New speaker name"
                            onChange={(e) => setSplitNewName(e.target.value)}
                            onKeyDown={(e) => { if (e.key === 'Escape') cancelSplit(); }}
                            className="px-1 py-0.5 rounded text-[11px] bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-amber-400 focus:outline-none"
                            style={{ width: '120px' }}
                          />
                        )}
                      </span>
                    )}
                    {segment.speaker && firstIndexBySpeaker.get(segment.speaker) === idx && (() => {
                      const match = transcription.speaker_matches?.[segment.speaker];
                      if (!match || !(match.user_id || match.person_id)) return null;
                      const pct = match.confidence != null ? Math.round(match.confidence * 100) : null;
                      if (match.status === 'auto') {
                        return (
                          <span className="inline-flex items-center gap-1 ml-1 px-1.5 py-0.5 rounded text-[10px] font-medium bg-violet-100 dark:bg-violet-900/50 text-violet-800 dark:text-violet-200" title={match.source === 'microphone' ? `The only voice at the microphone of ${match.display_name}. Confirm or reject.` : `Voice matched to ${match.display_name}${pct != null ? ` (${pct}% similarity)` : ''}. Confirm or reject.`}>
                            <UserCheck className="w-3 h-3" />
                            auto{pct != null ? ` · ${pct}%` : ''}
                            {onMatchDecision && (
                              <>
                                <button
                                  className="ml-1 px-1 rounded bg-white/70 dark:bg-gray-900/40 hover:bg-green-200 dark:hover:bg-green-800/60"
                                  title={canEnroll ? 'Confirm and enrol this voice for future recordings' : 'Confirm'}
                                  onClick={(e) => { e.stopPropagation(); onMatchDecision(segment.speaker!, 'confirm', !!canEnroll); }}
                                >
                                  ✓
                                </button>
                                <button
                                  className="px-1 rounded bg-white/70 dark:bg-gray-900/40 hover:bg-red-200 dark:hover:bg-red-800/60"
                                  title="Reject: this is not that person"
                                  onClick={(e) => { e.stopPropagation(); onMatchDecision(segment.speaker!, 'reject', false); }}
                                >
                                  ✗
                                </button>
                              </>
                            )}
                          </span>
                        );
                      }
                      if (match.status === 'confirmed') {
                        return (
                          <span className="inline-flex items-center gap-0.5 ml-1 text-[10px] text-green-700 dark:text-green-300" title={`Identity confirmed${match.enrolled_as ? ' and voice enrolled' : ''}`}>
                            <UserCheck className="w-3 h-3" />
                          </span>
                        );
                      }
                      return null;
                    })()}
                    {segment.confidence != null && segment.confidence < LOW_CONFIDENCE && (
                      <span
                        className="inline-flex items-center ml-1 text-amber-500"
                        title={`Low alignment confidence (${Math.round(segment.confidence * 100)}%): timestamps and speaker for this segment may be off`}
                      >
                        <AlertTriangle className="w-3 h-3" />
                      </span>
                    )}
                  </div>
                )}
                {editingTextIndex === idx ? (
                  <textarea
                    ref={editTextRef}
                    defaultValue={segment.text}
                    onChange={(e) => {
                      e.target.style.height = 'auto';
                      e.target.style.height = e.target.scrollHeight + 'px';
                    }}
                    onBlur={saveTextEdit}
                    onKeyDown={handleTextKeyDown}
                    className="w-full text-sm text-gray-700 dark:text-gray-300 bg-white dark:bg-gray-700 border-2 border-blue-500 rounded px-2 py-1 outline-none resize-none"
                    rows={1}
                  />
                ) : (
                  <p
                    className={`text-sm text-gray-700 dark:text-gray-300 ${
                      onSegmentTextUpdate ? 'cursor-pointer hover:bg-gray-100 dark:hover:bg-gray-600/50 rounded px-1 -mx-1 transition-colors' : ''
                    }`}
                    onClick={() => handleSegmentClick(idx)}
                    onDoubleClick={cancelPendingEdit}
                    onMouseUp={(e) => handleSegmentMouseUp(idx, e.currentTarget)}
                    title={splittingIndex === idx ? 'Click a word to split before it' : onSegmentTextUpdate ? 'Click to edit the text, or select words to replace them' : undefined}
                  >
                    {splittingIndex === idx
                      ? renderWords(segment, idx)
                      : searching
                        ? renderHighlighted(segment, idx)
                        : segment.words && segment.words.length > 0 && currentTime !== undefined
                          ? <SegmentWords words={segment.words} activeTime={isActive ? currentTime : undefined} />
                          : segment.text}
                    {onSegmentTextUpdate && (
                      <Pencil className="w-3 h-3 inline-block ml-1 opacity-0 group-hover:opacity-40 transition-opacity" />
                    )}
                  </p>
                )}
              </div>
            </div>
          );
        })}
      </div>

      <div className="mt-6 p-4 bg-gray-50 dark:bg-gray-700 rounded-lg">
        <h4 className="text-sm font-semibold text-gray-900 dark:text-white mb-2">Full Text</h4>
        <p className="text-sm text-gray-700 dark:text-gray-300 line-clamp-6 whitespace-pre-wrap">
          {transcription.text}
        </p>
      </div>

      {picked && (
        <div
          ref={pickRef}
          data-testid="replace-picked"
          className="fixed z-40 w-80 bg-white dark:bg-gray-800 rounded-lg shadow-xl border border-gray-200 dark:border-gray-600 p-3 space-y-2"
          style={{ top: Math.min(picked.top, window.innerHeight - 190), left: picked.left }}
        >
          <label className="block text-xs text-gray-500 dark:text-gray-400">
            Replace <span className="font-medium text-gray-900 dark:text-white">{picked.text}</span> with
            <input
              autoFocus
              value={pickReplace}
              onChange={(e) => setPickReplace(e.target.value)}
              onFocus={(e) => e.target.select()}
              onKeyDown={(e) => {
                if (e.key === 'Enter') { e.preventDefault(); applyPick(); }
              }}
              className="mt-1 w-full px-2 py-1.5 text-sm bg-white dark:bg-gray-700 text-gray-900 dark:text-white border border-gray-300 dark:border-gray-600 rounded focus:outline-none focus:ring-2 focus:ring-blue-500/50"
            />
          </label>
          {onFindReplace && pickMatches.length > 1 && (
            <label className="flex items-center gap-2 text-xs text-gray-700 dark:text-gray-300 cursor-pointer">
              <input type="checkbox" checked={pickEverywhere} onChange={(e) => setPickEverywhere(e.target.checked)} className="w-3.5 h-3.5 rounded border-gray-300 text-blue-600" />
              Everywhere in this transcript ({pickMatches.length})
            </label>
          )}
          {onAddToVocabulary && (
            <label className="flex items-center gap-2 text-xs text-gray-700 dark:text-gray-300 cursor-pointer">
              <input type="checkbox" checked={pickRemember} onChange={(e) => setPickRemember(e.target.checked)} className="w-3.5 h-3.5 rounded border-gray-300 text-blue-600" />
              Remember for next time (add to vocabulary)
            </label>
          )}
          {pickError && <p className="text-xs text-red-600 dark:text-red-400">{pickError}</p>}
          <div className="flex justify-end gap-2 pt-1">
            <button type="button" onClick={closePick} className="px-2.5 py-1 text-xs text-gray-600 dark:text-gray-300 hover:text-gray-900 dark:hover:text-white">
              Cancel
            </button>
            <button
              type="button"
              onClick={applyPick}
              disabled={pickBusy || !pickReplace.trim() || pickReplace.trim() === picked.text}
              className="px-3 py-1 text-xs font-medium rounded bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50"
            >
              {pickBusy ? 'Replacing…' : 'Replace'}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
