export type UserRole = 'admin' | 'template_manager' | 'user';
export type UserStatus = 'active' | 'pending' | 'rejected';
export type RegistrationSource = 'self_registered' | 'admin_created' | 'oidc';

export interface User {
  id: string;
  email: string;
  display_name: string | null;
  role: UserRole;
  is_active: boolean;
  status: UserStatus;
  registration_source: RegistrationSource;
  force_password_reset: boolean;
  created_at: string;
}

export interface AuthTokens {
  access_token: string;
  token_type: string;
  force_password_reset?: boolean;
}

export interface RegisterResult {
  user: User;
  message: string | null;
}

export interface RegistrationSettings {
  registration_enabled: boolean;
  approval_required: boolean;
  allowed_domains: string[];
}

export type TranscriptionStatus = 'pending' | 'queued' | 'processing' | 'completed' | 'failed' | 'cancelled';

export interface TranscriptionWord {
  word: string;
  start: number;
  end: number;
  /** CTC alignment score 0..1 (0 = interpolated, not aligned); none when the
   *  transcription model timed the word itself */
  score?: number | null;
}

export interface TranscriptionSegment {
  start: number;
  end: number;
  text: string;
  speaker?: string;
  /** Mean alignment confidence 0..1 (VoxHub wordalign pipeline only) */
  confidence?: number | null;
  /** Word timestamps (VoxHub wordalign pipeline only) */
  words?: TranscriptionWord[] | null;
}

/** A stretch of the recording with speech but no text. */
export interface UntranscribedSpan {
  start: number;
  end: number;
  /** error: the transcription of it failed; no_text: the model gave none */
  reason: 'error' | 'no_text';
}

export type VoiceSource = 'stored' | 'audio' | null;

/** What each speaker of a transcription can be enrolled from. */
export interface VoiceSources {
  fingerprinting_enabled: boolean;
  retention_enabled: boolean;
  audio_available: boolean;
  sources: Record<string, VoiceSource>;
}

export type SpeakerMatchStatus = 'auto' | 'confirmed' | 'rejected' | 'unmatched';

/** Voice-fingerprint identification result for one diarization label. */
export interface SpeakerMatch {
  profile_id?: string | null;
  user_id?: string | null;
  /** A person without an account, one of the owner's known voices */
  person_id?: string | null;
  display_name?: string | null;
  distance?: number | null;
  confidence?: number | null;
  status: SpeakerMatchStatus;
  /** Named for being alone at the microphone (desktop app), not by the voice */
  source?: 'microphone' | null;
  /** Label of the voice profile created when the user confirmed with enrol */
  enrolled_as?: string | null;
}

export type PermissionLevel = 'owner' | 'write' | 'read';

export interface Collection {
  id: string;
  user_id: string;
  name: string;
  color: string | null;
  description: string | null;
  created_at: string;
  updated_at: string;
  transcription_count: number;
  permission_level?: PermissionLevel | null;
  shared_by?: string | null;
}

export type RecordingType = 'record' | 'whisper';

export interface Transcription {
  id: string;
  user_id: string;
  filename: string;
  original_filename: string;
  recording_type: RecordingType;
  title: string | null;
  /** Every collection it is in, whoever filed it; show the ones in GET /collections */
  collection_ids: string[];
  audio_duration: number | null;
  language: string;
  text: string;
  segments: TranscriptionSegment[];
  speakers: Record<string, string>;
  status: TranscriptionStatus;
  error_message: string | null;
  notes: string | null;
  queue_position: number | null;
  progress: number | null;
  progress_stage: string | null;
  queued_at: string | null;
  started_at: string | null;
  completed_at: string | null;
  keep_audio: boolean;
  audio_available: boolean;
  auto_summarize: boolean;
  auto_summarize_template_id: string | null;
  is_pinned: boolean;
  failed_audio_expires_at: string | null;
  /** For combined transcriptions: ordered list of source recording
   *  filenames that were merged. null on normal single-source rows. */
  combined_sources: string[] | null;
  /** Speaker-count hint given at upload (forwarded to the diarizer) */
  num_speakers?: number | null;
  /** Automatic speaker identification results keyed by diarization label */
  speaker_matches?: Record<string, SpeakerMatch> | null;
  /** The HiDock the audio was pulled from: device key (serial) and model id.
   *  null for web uploads, combined recordings and rows not matched to a device yet. */
  source_device_serial?: string | null;
  source_device_model?: string | null;
  /** Where the audio came from; null on combined recordings and rows created before it was recorded. */
  source_kind?: 'device' | 'upload' | 'recording' | 'desktop' | null;
  /** Holes in the transcript; null when it is complete */
  untranscribed?: UntranscribedSpan[] | null;
  /** What the transcription model did with the vocabulary it was sent; null when none was sent */
  vocabulary_bias?: 'used' | 'ignored' | null;
  /** The review by the LLM was asked for when the transcription was queued */
  review_requested?: boolean;
  /** null when the transcript was never reviewed */
  review_status?: ReviewStatus | null;
  review?: TranscriptReview | null;
  created_at: string;
  updated_at: string;
  permission_level?: PermissionLevel | null;
  shared_by?: string | null;
}

export type ReviewStatus = 'pending' | 'running' | 'completed' | 'failed';

/** A vocabulary term the review put back, everywhere it did */
export interface ReviewCorrection {
  id: number;
  /** The words that were in the transcript */
  from: string;
  /** The vocabulary term */
  to: string;
  /** One segment index per replacement made */
  segments: number[];
  undone: boolean;
}

/** Words the review found suspicious without a vocabulary term to put there: applied only by the user */
export interface ReviewSuggestion {
  id: number;
  from: string;
  /** What would stand there: the review's proposal, or the user's own words */
  to: string;
  /** What the review proposed, once the user put other words in `to` */
  proposed?: string;
  segments: number[];
  state: 'open' | 'applied' | 'dismissed';
}

/** What the review of a transcript by the LLM did (Transcription.review) */
export interface TranscriptReview {
  requested_at: string | null;
  started_at: string | null;
  completed_at: string | null;
  model: string | null;
  seconds: number;
  /** Vocabulary terms the review worked with */
  terms: number;
  /** Parts the transcript was cut into, and how many are done */
  chunks: number;
  chunks_done: number;
  error: string | null;
  corrections: ReviewCorrection[];
  suggestions: ReviewSuggestion[];
  /** After "undo all": passages left alone because they were edited since */
  left_edited?: number;
}

// Access control types
export type SharingPolicy = 'creator_only' | 'members_allowed';

export interface UserGroup {
  id: string;
  name: string;
  description: string | null;
  created_by: string;
  owner_id: string;
  sharing_policy: SharingPolicy;
  created_at: string;
  updated_at: string;
  member_count: number;
  is_owner: boolean;
}

export interface UserGroupDetail extends UserGroup {
  members: GroupMember[];
}

export interface GroupMember {
  id: string;
  email: string;
  display_name: string | null;
  role: string;
}

export interface ResourceShare {
  id: string;
  resource_type: 'transcription' | 'collection';
  resource_id: string;
  grantee_type: 'user' | 'group';
  grantee_id: string;
  permission: 'read' | 'write';
  granted_by: string;
  created_at: string;
  grantee?: {
    id: string;
    name: string;
    email?: string;
    type: 'user' | 'group';
  } | null;
}

export interface SharedWithMeItem {
  resource_type: 'transcription' | 'collection';
  resource_id: string;
  resource_name: string;
  permission: 'read' | 'write';
  shared_by_name: string;
  shared_at: string;
}

export type TemplateTargetType = 'record' | 'whisper' | 'both';
export type TemplateVisibility = 'private' | 'pending_review' | 'public';

export interface SummaryTemplate {
  id: string;
  name: string;
  description: string;
  prompt_template: string;
  category: string | null;
  target_type: TemplateTargetType;
  created_by: string;
  visibility: TemplateVisibility;
  reviewed_by: string | null;
  reviewed_at: string | null;
  review_feedback: string | null;
  is_active: boolean;
  is_default: boolean;
  created_at: string;
  updated_at: string;
}

export interface AppNotification {
  id: string;
  type: string;
  title: string;
  body: string | null;
  link: string | null;
  is_read: boolean;
  created_at: string;
}

export interface NotificationCount {
  total: number;
  unread: number;
}

export type SummaryStatus = 'pending' | 'processing' | 'completed' | 'failed' | 'cancelled';
/** While processing: 'waiting' (no token yet), 'thinking', 'writing'; 'queued' while pending. */
export type SummaryPhase = 'queued' | 'waiting' | 'thinking' | 'writing';
export type ReasoningLevel = 'default' | 'off' | 'on' | 'low' | 'medium' | 'high';

export interface Summary {
  id: string;
  transcription_id: string;
  template_id: string | null;
  /** Partial while writing, empty while pending. */
  content: string;
  model_used: string;
  created_at: string;
  status: SummaryStatus;
  phase: SummaryPhase | null;
  /** Failure reason, or a warning on a completed summary (e.g. truncated output). */
  error_message: string | null;
  reasoning_level: ReasoningLevel | null;
  /** The model's reasoning, split out of the answer. Partial while thinking. */
  reasoning: string | null;
  started_at: string | null;
  completed_at: string | null;
  updated_at: string | null;
  /** 1 = next in the summary queue; null unless pending. */
  queue_position: number | null;
}

export const ACTIVE_SUMMARY_STATUSES: SummaryStatus[] = ['pending', 'processing'];

export interface LlmFeatures {
  model: string;
  reasoning_control: string;
  /** Empty when the admin did not configure a reasoning control: hide the selector. */
  reasoning_levels: { value: Exclude<ReasoningLevel, 'default'>; label: string }[];
  reasoning_default: Exclude<ReasoningLevel, 'default'> | null;
}

export interface ChatMessage {
  role: 'system' | 'user' | 'assistant';
  content: string;
}

/** What the model gets to see about a transcription in the chat. */
export interface ChatContext {
  /** Include the transcript (whole, or narrowed by speakers / time). */
  transcript: boolean;
  /** Speaker labels to keep; undefined = every speaker. */
  speakers?: string[];
  /** Time slice in seconds; undefined = whole recording. */
  start?: number;
  end?: number;
  /** Completed summaries to include verbatim. */
  summary_ids: string[];
}

export type ChatPhase = 'waiting' | 'thinking' | 'writing';

/** One frame of the chat SSE stream (see backend routers/chat.py). */
export type ChatEvent =
  | { phase: ChatPhase }
  | { reasoning: string }
  | { content: string }
  | { final: { content: string; reasoning: string } }
  | { warning: string }
  | { done: { model: string; finish_reason: string | null; elapsed: number } }
  | { error: string };

export type DeviceModel =
  | 'hidock-h1' | 'hidock-h1e' | 'hidock-p1' | 'hidock-p1:mini' | 'hidock-h1:lite' | 'unknown';

export interface HiDockDevice {
  id: string;
  name: string;
  /** Display label, e.g. "P1". */
  model: string;
  deviceModel: DeviceModel;
  serialNumber: string;
  firmwareVersion: string;
  /** Firmware version as 0x00MMmmpp, used for feature gating. */
  versionNumber: number;
  connected: boolean;
  storageInfo?: StorageInfo;
}

/** Device-side toggles read with GET_SETTINGS. */
export interface DeviceSettings {
  /** Record calls automatically. */
  autoRecord: boolean;
  /** Play a "Recording started" alert for all participants (H1 ≥ 5.0.34, H1E ≥ 6.0.2). */
  notifyAboutRecording?: boolean;
  /** Chrome's WebUSB landing-page popup when the device is plugged in. */
  usbPopup?: boolean;
  /** Voice prompts on Bluetooth events (H1 ≥ 5.1.4, H1E ≥ 6.1.4). */
  bluetoothTone?: boolean;
  /** Keep Vibe-mic (Whisper) recordings on the device (P1 ≥ 1.4.4). */
  recordOnVibe?: boolean;
}

export type RecordingQuality = 'standard' | 'high';
export type AudioInputSource = 'device' | 'bluetooth';

export interface BatteryStatus {
  state: 'idle' | 'charging' | 'full';
  percent: number;
}

export interface BluetoothDevice {
  name: string;
  /** "AA-BB-CC-DD-EE-FF" */
  mac: string;
  rssi?: number;
  /** Class of device says headset/microphone. */
  audio?: boolean;
}

export interface BluetoothStatus {
  state: 'disconnected' | 'scanning' | 'connecting' | 'connected';
  device?: BluetoothDevice;
  /** Headphone battery, percent. */
  battery?: number;
}

export interface StorageInfo {
  totalSpace: number;
  usedSpace: number;
  freeSpace: number;
  fileCount: number;
}

/** What the connected HiDock is recording right now. */
export interface RecordingState {
  fileName: string;
  /** Elapsed seconds reported by the device; null when the firmware only gives the file name. */
  seconds: number | null;
  type: 'record' | 'whisper' | null;
}

/** A HiDock this user has connected before, with the files it held when last listed. */
export interface KnownDevice {
  serial: string;
  model: string | null;
  /** Name the user gave the device; null = show the model. */
  name: string | null;
  file_names: string[];
  files_seen_at: string | null;
}

export interface AudioRecording {
  id: string;
  fileName: string;
  size: number;
  duration: number;
  dateCreated: Date;
  fileVersion: number;
  signature?: Uint8Array;
}

export interface PaginatedResponse<T> {
  items: T[];
  total: number;
  skip: number;
  limit: number;
}

export interface QueueStatus {
  queue: Transcription[];
  total_in_queue: number;
  currently_processing: Transcription | null;
}

export interface QueueSSEEvent {
  event: 'queued' | 'position_update' | 'processing_started' | 'progress' | 'completed' | 'failed' | 'cancelled' | 'status';
  status?: string;
  progress?: number;
  stage?: string | null;
  queue_position?: number;
  error?: string;
  auto_summarize?: boolean;
  /** A review by the LLM starts now (it was asked for with the transcription) */
  review?: boolean;
}

// Voice fingerprinting
// OIDC / SSO types
export interface OIDCProviderInfo {
  slug: string;
  display_name: string;
  icon: string | null;
}

export interface OIDCAuthorizeResponse {
  authorize_url: string;
  state: string;
}

export interface OIDCProviderDetail {
  id: string;
  slug: string;
  display_name: string;
  icon: string | null;
  discovery_url: string;
  client_id: string;
  client_secret_masked: string;
  scopes: string;
  authorize_url_override: string | null;
  token_url_override: string | null;
  userinfo_url_override: string | null;
  jwks_uri_override: string | null;
  auto_provision: boolean;
  default_role: string;
  allowed_domains: string | null;
  require_approval: boolean;
  email_claim: string;
  name_claim: string;
  role_claim: string | null;
  role_mapping: string | null;
  is_enabled: boolean;
  sort_order: number;
  created_at: string;
  updated_at: string;
}

export interface OIDCDiscoveryTestResult {
  success: boolean;
  issuer: string | null;
  authorization_endpoint: string | null;
  token_endpoint: string | null;
  userinfo_endpoint: string | null;
  jwks_uri: string | null;
  scopes_supported: string[] | null;
  error: string | null;
}

export interface VoiceProfile {
  id: string;
  user_id: string;
  label: string;
  embedding_dim: number;
  is_active: boolean;
  created_at: string;
  updated_at: string;
}
