export const stable = /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

export function compare(left, right) {
  const parse = (value) => {
    if (typeof value !== "string") throw new Error("版本号必须是字符串");
    const normalized = value.trim().replace(/^v/i, "");
    if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(normalized)) {
      throw new Error(`无效的稳定版本号：${value}`);
    }
    return normalized.split(".").map(BigInt);
  };
  const a = parse(left);
  const b = parse(right);
  for (let i = 0; i < 3; i++) {
    if (a[i] !== b[i]) return a[i] > b[i] ? 1 : -1;
  }
  return 0;
}

export function extractCargoVersion(tomlText) {
  if (typeof tomlText !== "string") return null;
  const header = /^\s*\[package\]\s*$/m.exec(tomlText);
  if (!header) return null;
  const start = header.index + header[0].length;
  const rest = tomlText.slice(start);
  const end = rest.search(/^\s*\[/m);
  const section = end >= 0 ? rest.slice(0, end) : rest;
  const match = /^\s*version\s*=\s*"([^"]+)"/m.exec(section);
  return match ? match[1] : null;
}

export function extractChangelogSection(markdown, tag) {
  if (typeof markdown !== "string" || typeof tag !== "string") return "";
  const heading = `### ${tag} (`;
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const start = lines.findIndex((line) => line.startsWith(heading));
  if (start < 0) return "";
  let end = lines.findIndex((line, index) => index > start && /^#{1,3}\s/.test(line));
  if (end < 0) end = lines.length;
  return lines.slice(start, end).join("\n").trim();
}

export function releaseAssetNames(version, platform) {
  if (typeof version !== "string" || !stable.test(`v${version}`)) {
    throw new Error(`无效的稳定版本号：${version}`);
  }
  const base = `peek-panel-v${version}-${platform}`;
  if (platform === "windows-x64") {
    return { updater: `${base}.exe`, installers: [`${base}.msi`] };
  }
  if (platform === "macos-arm64") {
    return { updater: `${base}.tar.gz`, installers: [`${base}.dmg`] };
  }
  throw new Error("不支持的发布平台");
}

export function releasePlatforms(version) {
  const targets = {
    "windows-x64": "windows-x86_64",
    "macos-arm64": "darwin-aarch64",
  };
  return Object.fromEntries(
    Object.entries(targets).map(([platform, target]) => {
      const { updater, installers } = releaseAssetNames(version, platform);
      return [platform, { updater: { target, asset: updater }, installers }];
    }),
  );
}

export function platformAssetNames(platformConfig) {
  if (!platformConfig?.updater?.asset || !Array.isArray(platformConfig.installers)) {
    throw new Error("平台发布产物配置无效");
  }
  return [platformConfig.updater.asset, ...platformConfig.installers];
}

export function buildPlatformMetadata({ version, tag, sha, updater, installers }) {
  if (!updater?.target || !updater.asset || !updater.sha256 || !Number.isInteger(updater.size)) {
    throw new Error("更新产物元数据无效");
  }
  if (!Array.isArray(installers) || installers.length === 0) {
    throw new Error("缺少安装包元数据");
  }
  return {
    version,
    tag,
    sha,
    updater: {
      target: updater.target,
      asset: updater.asset,
      sha256: updater.sha256,
      size: updater.size,
    },
    installers: installers.map((installer) => ({
      asset: installer.asset,
      sha256: installer.sha256,
      size: installer.size,
    })),
  };
}

export function buildLatestManifest({ version, tag, notes, pubDate, platforms }) {
  return {
    version,
    tag,
    notes,
    pub_date: pubDate,
    platforms,
  };
}

export function buildSha256Sums(entries) {
  const list = Array.isArray(entries)
    ? entries
    : Object.entries(entries ?? {}).map(([name, sha256]) => ({ name, sha256 }));
  if (list.length === 0) throw new Error("缺少需要生成校验和的发布文件");
  const lines = list.map((entry) => {
    const name = entry?.name ?? entry?.asset ?? entry?.file;
    const sha256 = entry?.sha256 ?? entry?.digest ?? entry?.hash;
    if (typeof name !== "string" || !name) throw new Error("发布文件名称无效");
    if (typeof sha256 !== "string" || !/^[a-f\d]{64}$/i.test(sha256)) {
      throw new Error(`发布文件 SHA256 无效：${name}`);
    }
    return `${sha256.toLowerCase()}  ${name}`;
  });
  return `${lines.join("\n")}\n`;
}
