import { AlertTriangle } from 'lucide-react';
import type { UntranscribedSpan } from '@/types';

interface UntranscribedNoticeProps {
  spans: UntranscribedSpan[] | null | undefined;
  /** Jump the player there; without it (no audio loaded) the times are plain text. */
  onSeek?: (seconds: number) => void;
}

function clock(seconds: number) {
  const total = Math.max(0, Math.floor(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

function length(seconds: number) {
  const total = Math.max(1, Math.round(seconds));
  if (total < 60) return `${total} s`;
  const rest = total % 60;
  return rest ? `${Math.floor(total / 60)} min ${rest} s` : `${total / 60} min`;
}

/** Says where a transcript has holes: it would otherwise read as complete. */
export function UntranscribedNotice({ spans, onSeek }: UntranscribedNoticeProps) {
  if (!spans?.length) return null;
  const missing = spans.reduce((sum, s) => sum + Math.max(0, s.end - s.start), 0);
  return (
    <div
      role="status"
      className="rounded-lg border border-amber-300 dark:border-amber-700 bg-amber-50 dark:bg-amber-900/20 p-4 text-sm text-amber-900 dark:text-amber-100"
    >
      <div className="flex items-start gap-2">
        <AlertTriangle className="w-4 h-4 mt-0.5 flex-shrink-0" />
        <div className="min-w-0">
          <p className="font-medium">
            {spans.length === 1 ? 'A passage was not transcribed' : `${spans.length} passages were not transcribed`}
            {' '}({length(missing)} in all)
          </p>
          <p className="mt-0.5 text-amber-800 dark:text-amber-200">
            Someone seems to speak there, but no text came out. Summaries and answers do not know about it.
          </p>
          <ul className="mt-2 flex flex-wrap gap-2">
            {spans.map((span) => {
              const label = `${clock(span.start)} – ${clock(span.end)}`;
              const why = span.reason === 'error'
                ? 'The transcription of this passage failed'
                : 'The model returned no text for this passage';
              const look = 'px-2 py-0.5 rounded bg-amber-100 dark:bg-amber-900/50 tabular-nums';
              return (
                <li key={`${span.start}-${span.end}`}>
                  {onSeek ? (
                    <button
                      type="button"
                      onClick={() => onSeek(span.start)}
                      title={`${why}. Click to listen.`}
                      className={`${look} hover:bg-amber-200 dark:hover:bg-amber-800`}
                    >
                      {label}
                    </button>
                  ) : (
                    <span title={why} className={look}>{label}</span>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      </div>
    </div>
  );
}
