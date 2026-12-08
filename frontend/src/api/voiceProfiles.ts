import { apiClient } from './client';

export interface VoiceProfile {
  id: string;
  user_id: string;
  label: string;
  embedding_dim: number;
  is_active: boolean;
  created_at: string;
  updated_at: string;
}

/** A person the user named in a meeting, who has no account. */
export interface VoicePerson {
  id: string;
  name: string;
  samples: number;
  created_at: string;
}

export interface VoiceProfileListResponse {
  profiles: VoiceProfile[];
  total: number;
}

export const voiceProfilesApi = {
  /** List the current user's voice profiles. */
  async listProfiles(): Promise<VoiceProfileListResponse> {
    return apiClient.get<VoiceProfileListResponse>('/voice-profiles');
  },

  /** Upload a voice sample and create a new profile. */
  async createProfile(file: File | Blob, label: string = 'My voice'): Promise<VoiceProfile> {
    // Use the uploadFile helper for multipart/form-data
    const formData = new FormData();
    formData.append('file', file, file instanceof File ? file.name : 'recording.wav');
    formData.append('label', label);

    const token = localStorage.getItem('auth_token');
    const headers: HeadersInit = {};
    if (token) {
      headers['Authorization'] = `Bearer ${token}`;
    }

    const response = await fetch('/api/voice-profiles', {
      method: 'POST',
      headers,
      body: formData,
    });

    if (!response.ok) {
      const error = await response.json().catch(() => ({ message: 'An error occurred' }));
      throw new Error(error.detail || error.message || `HTTP ${response.status}`);
    }

    return response.json();
  },

  /** Delete a specific voice profile. */
  async deleteProfile(profileId: string): Promise<void> {
    await apiClient.delete(`/voice-profiles/${profileId}`);
  },

  /** Delete ALL voice profiles for the current user (GDPR erasure). */
  async deleteAllProfiles(): Promise<void> {
    await apiClient.delete('/voice-profiles');
  },

  /** The people the current user named, with their number of voice samples. */
  async listPeople(): Promise<VoicePerson[]> {
    return apiClient.get<VoicePerson[]>('/voice-profiles/people');
  },

  async renamePerson(personId: string, name: string): Promise<VoicePerson> {
    return apiClient.patch<VoicePerson>(`/voice-profiles/people/${personId}`, { name });
  },

  /** Forget a person and every voice sample kept for them. */
  async deletePerson(personId: string): Promise<void> {
    await apiClient.delete(`/voice-profiles/people/${personId}`);
  },

  /** Admin: how many per-transcription speaker embeddings are retained. */
  async adminCountTranscriptionEmbeddings(): Promise<{ count: number; retention_enabled: boolean }> {
    return apiClient.get('/voice-profiles/admin/transcription-embeddings');
  },

  /** Admin: delete every retained per-transcription speaker embedding. */
  async adminPurgeTranscriptionEmbeddings(): Promise<{ deleted: number }> {
    return apiClient.delete('/voice-profiles/admin/transcription-embeddings');
  },
};
