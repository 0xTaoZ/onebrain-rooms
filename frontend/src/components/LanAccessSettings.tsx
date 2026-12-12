import { useEffect, useState } from 'react';
import { useWorkspace } from '@/context/WorkspaceContext';
import { isLocalDesktopOrigin, lanApi } from '@/lib/lanApi';
import { copyPlainText } from '@/lib/clipboard';
import type { LanStatus } from '../../../shared/types';
import { encodeQrCode, qrCodeSvgPath } from '@/lib/qrCode';

// Scanning opens the sign-in page with the code in the URL fragment, which
// the browser never sends to the server; the page signs in with it.
export const lanPairingLink = (url: string, secret: string): string =>
  `${url.replace(/\/+$/, '')}/#pair=${secret}`;

function PairingQrCode({ modules, label }: { modules: boolean[][]; label: string }) {
  const size = modules.length + 8;
  return <svg role="img" aria-label={label} viewBox={`0 0 ${size} ${size}`} width={176} height={176} shapeRendering="crispEdges" className="rounded-md bg-white">
    <path d={qrCodeSvgPath(modules)} fill="#000" />
  </svg>;
}

export function LanAccessSettings() {
  const { locale, showToast } = useWorkspace();
  const zh = (locale === 'zh' || locale === 'zh-TW');
  const [status, setStatus] = useState<LanStatus | null>(null);
  const [address, setAddress] = useState('');
  const [secret, setSecret] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const local = isLocalDesktopOrigin();
  // Only when the link fits in a QR code; otherwise the code and its hint are left out.
  const qrModules = secret && status?.url ? encodeQrCode(lanPairingLink(status.url, secret)) : null;
  useEffect(() => {
    if (!local) return;
    let active = true;
    void lanApi.status().then(value => {
      if (!active) return;
      setStatus(value);
      if (value.suggested_bind_address) setAddress(value.suggested_bind_address);
    }).catch(() => { if (active) setError(zh ? (locale === 'zh-TW' ? '無法讀取內網狀態，請確認後台已更新。' : '无法读取内网状态，请确认后台已更新。') : 'Cannot read LAN status. Check that the backend is up to date.'); });
    return () => { active = false; };
  }, [local, zh]);
  if (!local) return null;
  const act = async (action: 'enable' | 'disable' | 'rotate') => {
    if (busy) return;
    setBusy(true); setError(null);
    // The old code stops working once a rotate starts; never leave it on screen.
    if (action !== 'enable') setSecret(null);
    try {
      if (action === 'disable') { setStatus(await lanApi.disable()); setSecret(null); }
      else {
        const result = action === 'enable' ? await lanApi.enable({ bind_address: address.trim() }) : await lanApi.rotate();
        setStatus(result.status); setSecret(result.pairing_secret);
      }
    } catch {
      setError(zh ? (locale === 'zh-TW' ? '操作失敗。請檢查這台電腦的 Tailscale 或內網 IPv4 位址，確認連接埠可用後重試。' : '操作失败。请检查这台电脑的 Tailscale 或内网 IPv4 地址，确认端口可用后重试。') : 'Could not apply the change. Check this computer’s Tailscale or private IPv4 address and retry.');
    } finally { setBusy(false); }
  };
  const copy = async (text: string) => showToast(await copyPlainText(text) ? (zh ? (locale === 'zh-TW' ? '已複製' : '已复制') : 'Copied') : (zh ? (locale === 'zh-TW' ? '複製失敗，請手動複製' : '复制失败，请手动复制') : 'Could not copy; select the text manually'));
  return <section className="space-y-2.5" aria-labelledby="lan-settings-title">
    <h4 id="lan-settings-title" className="settings-section-header">{zh ? (locale === 'zh-TW' ? '遠端存取（Tailscale 或內網）' : '远程访问（Tailscale 或内网）') : 'Remote access (Tailscale or LAN)'}</h4>
    <div className="settings-list-group rounded-lg border p-4 space-y-3">
      <p className="settings-row-description">{zh ? (locale === 'zh-TW' ? '在你的其他裝置上用瀏覽器控制這台電腦上的 OneBrain。推薦用 Tailscale 位址（100.x）：只有登入你 Tailscale 帳號的裝置能連上，在外面也能用。預設關閉，使用 HTTPS 和配對碼。' : '在你的其他设备上用浏览器控制这台电脑上的 OneBrain。推荐用 Tailscale 地址（100.x）：只有登录你 Tailscale 账号的设备能连上，在外面也能用。默认关闭，使用 HTTPS 和配对码。') : 'Control OneBrain on this computer from a browser on your other devices. The Tailscale address (100.x) is recommended: only devices signed in to your tailnet can connect, from anywhere. Off by default; uses HTTPS and a pairing code.'}</p>
      {!status?.enabled ? <div className="flex flex-wrap items-center gap-2">
        <input aria-label={zh ? (locale === 'zh-TW' ? '這台電腦的 Tailscale 或內網 IPv4 位址' : '这台电脑的 Tailscale 或内网 IPv4 地址') : 'This computer’s Tailscale or private IPv4 address'} value={address} placeholder="100.x.y.z / 192.168.1.10" onChange={event => setAddress(event.target.value)} className="rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] px-3 py-2 text-sm" />
        <button type="button" disabled={!status || !address.trim() || busy} onClick={() => void act('enable')} className="rounded-md bg-[var(--primary)] px-3 py-2 text-sm text-white disabled:opacity-50">{zh ? (locale === 'zh-TW' ? '開啟遠端存取' : '开启远程访问') : 'Enable remote access'}</button>
      </div> : <>
        <div className="flex flex-wrap items-center gap-2"><a href={status.url ?? undefined} target="_blank" rel="noreferrer" className="break-all text-sm text-[var(--primary)]">{status.url}</a><button type="button" onClick={() => status.url && void copy(status.url)} className="text-xs text-[var(--primary)]">{zh ? (locale === 'zh-TW' ? '複製網址' : '复制网址') : 'Copy URL'}</button></div>
        {secret && <div className="rounded-md bg-[var(--surface-2)] p-3 space-y-2"><p className="text-xs">{zh ? (locale === 'zh-TW' ? '在另一台裝置的登入頁輸入配對碼；此碼 10 分鐘內有效，僅可使用一次。登出後需在這台電腦上重新配對。' : '在另一台设备的登录页输入配对码；此码 10 分钟内有效，仅可使用一次。退出后需在这台电脑上重新配对。') : 'Enter this code on the other device’s sign-in page. It works once, within 10 minutes. After signing out, pair again from this computer.'}</p>{qrModules && <div className="flex flex-wrap items-center gap-3"><PairingQrCode modules={qrModules} label={zh ? (locale === 'zh-TW' ? '配對 QR Code' : '配对二维码') : 'Pairing QR code'} /><p className="max-w-[16rem] text-xs text-[var(--ink-muted)]">{zh ? (locale === 'zh-TW' ? '用手機相機掃描即可開啟並自動配對，不必手動輸入網址和配對碼。第一次連線仍需在手機上接受這台電腦的憑證。' : '用手机相机扫描即可打开并自动配对，不必手动输入网址和配对码。第一次连接仍需在手机上接受这台电脑的证书。') : 'Scan with your phone’s camera to open the page and pair, without typing the address or code. The first time, accept this computer’s certificate on the phone.'}</p></div>}<code className="block break-all select-text text-sm">{secret}</code><button type="button" onClick={() => void copy(secret)} className="text-xs text-[var(--primary)]">{zh ? (locale === 'zh-TW' ? '複製配對碼' : '复制配对码') : 'Copy pairing code'}</button></div>}
        <p className="settings-row-description">{zh ? (locale === 'zh-TW' ? '首次連線需在裝置上確認本機自簽名證書，並核對下方指紋。遠端控制的檔案和命令都在這台電腦上執行。' : '首次连接需在设备上确认本机自签名证书，并核对下方指纹。远程控制的文件和命令都在这台电脑上执行。') : 'On first connection, confirm this computer’s self-signed certificate and compare the fingerprint below. Remote files and commands run on this computer.'}</p>
        <p className="text-xs break-all select-text text-[var(--ink-tertiary)]">SHA-256: {status.certificate_sha256}</p>
        <div className="flex flex-wrap gap-3"><button type="button" disabled={busy} onClick={() => void act('rotate')} className="text-sm text-[var(--primary)]">{zh ? (locale === 'zh-TW' ? '重新配對並登出所有裝置' : '重新配对并退出所有设备') : 'Pair again and sign out devices'}</button><button type="button" disabled={busy} onClick={() => void act('disable')} className="text-sm text-red-600">{zh ? (locale === 'zh-TW' ? '關閉遠端存取' : '关闭远程访问') : 'Disable remote access'}</button></div>
      </>}
      {error && <p role="alert" className="text-xs text-red-600">{error}</p>}
    </div>
  </section>;
}
