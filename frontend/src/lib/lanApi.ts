import { ApiError, makeRequest } from './apiCore';
import type { LanEnableRequest, LanPairing, LanStatus } from '../../../shared/types';

export const isLocalDesktopOrigin = () =>
  typeof window !== 'undefined' && ['localhost', '127.0.0.1', '[::1]', '::1'].includes(window.location.hostname);

/**
 * The LAN routes answer with the value itself (and plain text on error),
 * not the usual `{ success, data }` envelope, so they are read here directly.
 */
export const readLanResponse = async <T>(response: Response): Promise<T> => {
  if (!response.ok) {
    const text = await response.text().catch(() => '');
    throw new ApiError(text.trim() || `Request failed with status ${response.status}`, response.status);
  }
  const body: unknown = await response.json();
  if (body && typeof body === 'object' && 'success' in body && 'data' in body) {
    return (body as { data: T }).data;
  }
  return body as T;
};

export const lanApi = {
  status: async (): Promise<LanStatus> => readLanResponse(await makeRequest('/api/lan', { cache: 'no-store' })),
  enable: async (request: LanEnableRequest): Promise<LanPairing> => readLanResponse(await makeRequest('/api/lan/enable', { method: 'POST', body: JSON.stringify(request) })),
  disable: async (): Promise<LanStatus> => readLanResponse(await makeRequest('/api/lan/disable', { method: 'POST' })),
  rotate: async (): Promise<LanPairing> => readLanResponse(await makeRequest('/api/lan/rotate', { method: 'POST' })),
};
