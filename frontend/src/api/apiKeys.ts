import { apiClient } from './client';

/** A key an app outside the browser uses to act as the user. */
export interface ApiKey {
  id: string;
  name: string;
  /** First characters of the key ("ohn_AbC123"), to recognise it in a list. */
  prefix: string;
  scopes: string[];
  created_at: string;
  last_used_at: string | null;
  /** null = never expires */
  expires_at: string | null;
}

/** Answer to a creation: the only time the key itself is returned. */
export interface CreatedApiKey extends ApiKey {
  key: string;
}

export interface AdminApiKey extends ApiKey {
  user_id: string;
  user_email: string;
  user_display_name: string | null;
}

export const apiKeysApi = {
  async list(): Promise<ApiKey[]> {
    return apiClient.get<ApiKey[]>('/api-keys');
  },

  /**
   * `expiresInDays` null = the key never expires. `scopes` omitted = what
   * the server gives by default (dictation: audio in, text out, nothing kept).
   */
  async create(name: string, expiresInDays: number | null, scopes?: string[]): Promise<CreatedApiKey> {
    return apiClient.post<CreatedApiKey>('/api-keys', { name, expires_in_days: expiresInDays, scopes });
  },

  async revoke(id: string): Promise<void> {
    await apiClient.delete(`/api-keys/${id}`);
  },

  /** Admin: every user's keys. */
  async adminList(): Promise<AdminApiKey[]> {
    return apiClient.get<AdminApiKey[]>('/api-keys/admin/all');
  },

  async adminRevoke(id: string): Promise<void> {
    await apiClient.delete(`/api-keys/admin/${id}`);
  },
};
