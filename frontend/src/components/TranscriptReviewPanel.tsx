import { useState } from 'react';
import { AlertTriangle, ArrowRight, BookA, Check, Loader, RotateCcw, Sparkles, Undo2, X } from 'lucide-react';
import { transcriptionsApi } from '@/api/transcriptions';
import type { ReviewCorrection, ReviewSuggestion, Transcription } from '@/types';

interface TranscriptReviewPanelProps {
  transcription: Transcription;
  /** The admin allows reviews (transcript_review_enabled) */
  enabled: boolean;
  canEdit: boolean;
  /** The transcription as the server returned it after an action */
  onChange: (updated: Transcription) => void;
  /** Bring a passage of the transcript into view */
  onShowSegment?: (segmentIndex: number) => void;
  /** Save "heard as" → term to the vocabulary */
  onAddToVocabulary?: (heardAs: string, term: string) => void;
}

const times = (n: number) => (n > 1 ? ` ×${n}` : '');

/** A pair of the review: what was in the transcript, and what stands (or would stand) there. */
function Pair({ from, to, muted, onClick }: { from: string; to: string; muted?: boolean; onClick?: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={!onClick}
      title={onClick ? 'Show it in the transcript' : undefined}
      className={`inline-flex items-center gap-1.5 text-sm text-left ${onClick ? 'hover:underline' : ''} ${muted ? 'opacity-50' : ''}`}
    >
      <span className="text-gray-500 dark:text-gray-400 line-through decoration-gray-400/60">{from}</span>
      <ArrowRight className="w-3 h-3 text-gray-400 flex-shrink-0" />
      <span className="font-medium text-gray-900 dark:text-white">{to}</span>
    </button>
  );
}

const smallButton =
  'inline-flex items-center gap-1 px-2 py-1 text-xs font-medium rounded border border-gray-300 dark:border-gray-600 text-gray-700 dark:text-gray-300 hover:bg-gray-100 dark:hover:bg-gray-700 disabled:opacity-50 transition-colors';

/**
 * The review of a transcript by the LLM: start it, follow it, see what it
 * corrected with the vocabulary (and take that back), and decide on the words
 * it only suggests.
 */
export function TranscriptReviewPanel({
  transcription,
  enabled,
  canEdit,
  onChange,
  onShowSegment,
  onAddToVocabulary,
}: TranscriptReviewPanelProps) {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const status = transcription.review_status ?? null;
  const review = transcription.review ?? null;
  const running = status === 'pending' || status === 'running';

  if (transcription.status !== 'completed') return null;
  // Nothing to show to someone who can neither start a review nor see one
  if (!review && !(enabled && canEdit)) return null;

  const act = async (key: string, action: () => Promise<Transcription>, after?: () => void) => {
    setBusy(key);
    setError(null);
    try {
      onChange(await action());
      after?.();
    } catch (err: any) {
      setError(err?.message || 'That did not work');
    } finally {
      setBusy(null);
    }
  };

  const start = () => {
    if (review && review.corrections.some((c) => !c.undone)) {
      const sure = window.confirm(
        'Review the transcript again?\n\nThe corrections of the previous review stay in the text, and can no longer be undone from here.',
      );
      if (!sure) return;
    }
    act('start', () => transcriptionsApi.startReview(transcription.id));
  };

  const corrections: ReviewCorrection[] = review?.corrections ?? [];
  const suggestions: ReviewSuggestion[] = (review?.suggestions ?? []).filter((s) => s.state !== 'dismissed');
  const dismissed = (review?.suggestions ?? []).length - suggestions.length;
  const made = corrections.filter((c) => !c.undone).reduce((sum, c) => sum + c.segments.length, 0);
  const open = suggestions.filter((s) => s.state === 'open').length;
  const somethingToUndo = corrections.some((c) => !c.undone) || suggestions.some((s) => s.state === 'applied');

  const bias =
    transcription.vocabulary_bias === 'used'
      ? 'The speech model already used your vocabulary for this transcription.'
      : transcription.vocabulary_bias === 'ignored'
        ? 'The speech model cannot be given a vocabulary: this review is how your terms get back in.'
        : null;

  return (
    <div
      data-testid="review-panel"
      className="bg-white dark:bg-gray-800 rounded-lg border border-gray-200 dark:border-gray-700 p-4 space-y-3"
    >
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0">
          <h3 className="text-sm font-semibold text-gray-900 dark:text-white flex items-center gap-2">
            <Sparkles className="w-4 h-4 text-primary-600 dark:text-primary-400" />
            AI review
            {running && <Loader className="w-3.5 h-3.5 animate-spin text-gray-400" />}
          </h3>
          <p className="text-xs text-gray-500 dark:text-gray-400 mt-1">
            {running ? (
              review && review.chunks > 0
                ? `Reading the transcript: part ${Math.min(review.chunks_done + 1, review.chunks)} of ${review.chunks}${made ? `, ${made} correction${made > 1 ? 's' : ''} so far` : ''}`
                : 'Waiting for the language model…'
            ) : review ? (
              <>
                {status === 'failed' ? 'The review did not finish. ' : ''}
                {made} correction{made === 1 ? '' : 's'} with your vocabulary
                {open > 0 ? `, ${open} suggestion${open > 1 ? 's' : ''} to look at` : ''}
                {review.model ? ` · ${review.model}` : ''}
                {review.seconds ? ` · ${Math.round(review.seconds)} s` : ''}
              </>
            ) : (
              'The language model reads the transcript and puts your vocabulary back where a term was misheard. Other words that look misheard are only suggested. A long recording takes a few minutes.'
            )}
          </p>
          {!running && bias && <p className="text-xs text-gray-500 dark:text-gray-400 mt-1">{bias}</p>}
        </div>
        {enabled && canEdit && !running && (
          <div className="flex items-center gap-2 flex-shrink-0">
            {review && somethingToUndo && (
              <button
                type="button"
                className={smallButton}
                disabled={busy !== null}
                onClick={() => act('undo-all', () => transcriptionsApi.undoReview(transcription.id))}
              >
                <Undo2 className="w-3.5 h-3.5" />
                Undo all
              </button>
            )}
            <button
              type="button"
              onClick={start}
              disabled={busy !== null}
              className={
                review
                  ? smallButton
                  : 'inline-flex items-center gap-1.5 px-3 py-1.5 text-sm font-medium rounded-lg bg-primary-600 text-white hover:bg-primary-700 disabled:opacity-50 transition-colors'
              }
            >
              {busy === 'start' ? <Loader className="w-3.5 h-3.5 animate-spin" /> : review ? <RotateCcw className="w-3.5 h-3.5" /> : <Sparkles className="w-3.5 h-3.5" />}
              {review ? 'Review again' : 'Review with AI'}
            </button>
          </div>
        )}
      </div>

      {(error || review?.error) && (
        <p className="text-xs text-amber-700 dark:text-amber-400 flex items-start gap-1.5">
          <AlertTriangle className="w-3.5 h-3.5 mt-0.5 flex-shrink-0" />
          <span>{error || review?.error}</span>
        </p>
      )}
      {review && !running && (review.left_edited ?? 0) > 0 && (
        <p className="text-xs text-gray-500 dark:text-gray-400">
          {review.left_edited} passage{review.left_edited === 1 ? ' was' : 's were'} edited after the review and left as {review.left_edited === 1 ? 'it is' : 'they are'}.
        </p>
      )}
      {review && !running && review.terms === 0 && (
        <p className="text-xs text-gray-500 dark:text-gray-400">
          Your vocabulary is empty: add terms (in Settings, or in a collection) so that the review has something to put back.
        </p>
      )}

      {corrections.length > 0 && (
        <div>
          <p className="text-xs font-medium uppercase tracking-wide text-gray-500 dark:text-gray-400 mb-1.5">Corrected with your vocabulary</p>
          <ul className="divide-y divide-gray-100 dark:divide-gray-700/60">
            {corrections.map((c) => (
              <li key={c.id} className="flex items-center justify-between gap-3 py-1.5">
                <span className="min-w-0">
                  <Pair from={c.from} to={c.to} muted={c.undone} onClick={onShowSegment ? () => onShowSegment(c.segments[0]) : undefined} />
                  <span className="text-xs text-gray-400">{times(c.segments.length)}{c.undone ? ' · undone' : ''}</span>
                </span>
                {canEdit && !running && (
                  <button
                    type="button"
                    className={smallButton}
                    disabled={busy !== null}
                    onClick={() => act(`c${c.id}`, () => transcriptionsApi.setReviewCorrection(transcription.id, c.id, !c.undone))}
                  >
                    {busy === `c${c.id}` ? <Loader className="w-3 h-3 animate-spin" /> : c.undone ? <RotateCcw className="w-3 h-3" /> : <Undo2 className="w-3 h-3" />}
                    {c.undone ? 'Redo' : 'Undo'}
                  </button>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}

      {suggestions.length > 0 && (
        <div>
          <p className="text-xs font-medium uppercase tracking-wide text-gray-500 dark:text-gray-400 mb-1.5">
            Suggestions (not applied)
          </p>
          <ul className="divide-y divide-gray-100 dark:divide-gray-700/60">
            {suggestions.map((s) => (
              <li key={s.id} className="flex items-center justify-between gap-3 py-1.5">
                <span className="min-w-0">
                  <Pair from={s.from} to={s.to} onClick={onShowSegment ? () => onShowSegment(s.segments[0]) : undefined} />
                  <span className="text-xs text-gray-400">{times(s.segments.length)}{s.state === 'applied' ? ' · applied' : ''}</span>
                </span>
                {canEdit && !running && (
                  <span className="flex items-center gap-1.5 flex-shrink-0">
                    {s.state === 'applied' ? (
                      <button
                        type="button"
                        className={smallButton}
                        disabled={busy !== null}
                        onClick={() => act(`s${s.id}`, () => transcriptionsApi.setReviewSuggestion(transcription.id, s.id, 'open'))}
                      >
                        <Undo2 className="w-3 h-3" />
                        Undo
                      </button>
                    ) : (
                      <>
                        <button
                          type="button"
                          className={smallButton}
                          disabled={busy !== null}
                          onClick={() => act(`s${s.id}`, () => transcriptionsApi.setReviewSuggestion(transcription.id, s.id, 'applied'))}
                        >
                          {busy === `s${s.id}` ? <Loader className="w-3 h-3 animate-spin" /> : <Check className="w-3 h-3" />}
                          Apply
                        </button>
                        {onAddToVocabulary && (
                          <button
                            type="button"
                            className={smallButton}
                            disabled={busy !== null}
                            title="Apply it, and add the word to your vocabulary so that the next transcriptions get it right"
                            onClick={() =>
                              act(
                                `s${s.id}`,
                                () => transcriptionsApi.setReviewSuggestion(transcription.id, s.id, 'applied'),
                                () => onAddToVocabulary(s.from, s.to),
                              )
                            }
                          >
                            <BookA className="w-3 h-3" />
                            Apply and remember
                          </button>
                        )}
                        <button
                          type="button"
                          className={smallButton}
                          disabled={busy !== null}
                          title="Not an error: leave the transcript as it is"
                          onClick={() => act(`s${s.id}`, () => transcriptionsApi.setReviewSuggestion(transcription.id, s.id, 'dismissed'))}
                        >
                          <X className="w-3 h-3" />
                          Dismiss
                        </button>
                      </>
                    )}
                  </span>
                )}
              </li>
            ))}
          </ul>
          {dismissed > 0 && (
            <p className="text-xs text-gray-400 mt-1">{dismissed} dismissed</p>
          )}
        </div>
      )}
    </div>
  );
}
