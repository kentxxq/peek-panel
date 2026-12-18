import {
  readFileSync,
  writeFileSync,
  mkdirSync,
  copyFileSync,
  existsSync,
  rmSync,
  chmodSync,
} from "node:fs";
import { join, basename, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  stable,
  compare,
  extractCargoVersion,
  extractChangelogSection,
  releasePlatforms,
  platformAssetNames,
  buildPlatformMetadata,
  buildLatestManifest,
  buildSha256Sums,
} from "./release-utils.mjs";

const tag = process.env.RELEASE_TAG ?? process.env.GITHUB_REF_NAME;
const repository = process.env.GITHUB_REPOSITORY;
const sha = process.env.RELEASE_SHA ?? process.env.GITHUB_SHA;
const releaseDirectory = process.env.RUNNER_TEMP
  ? join(process.env.RUNNER_TEMP, "peek-panel-release")
  : "debug/tmpfile-AI-release-stage";

function releaseNotesWithoutDownloads(body) {
  return String(body ?? "")
    .replace(/\r?\n\r?\n<!-- peek-panel-downloads:start -->[\s\S]*?<!-- peek-panel-downloads:end -->/g, "")
    .trim();
}

function releaseDownloadFooter(platformFiles) {
  const downloadLink = (asset) =>
    `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(asset)}`;
  const windows = platformFiles["windows-x64"];
  const macos = platformFiles["macos-arm64"];
  return [
    "<!-- peek-panel-downloads:start -->",
    "---",
    "",
    "### 下载",
    "",
    `- Windows x64 安装包：[${windows.installers[0]}](${downloadLink(windows.installers[0])})`,
    `- macOS arm64 安装镜像：[${macos.installers[0]}](${downloadLink(macos.installers[0])})`,
    `- Windows x64 便携单文件：[${windows.updater.asset}](${downloadLink(windows.updater.asset)})`,
    `- macOS arm64 压缩包：[${macos.updater.asset}](${downloadLink(macos.updater.asset)})`,
    "<!-- peek-panel-downloads:end -->",
  ].join("\n");
}

function run(command, args, options = {}) {
  try {
    return execFileSync(command, args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      ...options,
    }).trim();
  } catch (error) {
    const hint =
      command === "gh" && /workflow.*scope/i.test(String(error.stderr))
        ? "：GitHub 要求 workflow 权限，请检查 Release 的 target 是否与默认分支的工作流不同"
        : "";
    throw new Error(`${command} ${args.slice(0, 2).join(" ")} 执行失败（退出码 ${error.status ?? "未知"}）${hint}`);
  }
}

function validateVersion() {
  if (!stable.test(tag ?? "")) throw new Error("发布标签必须为 vX.Y.Z，不支持预发布版本");
  const version = tag.slice(1);
  const cargoVersion = extractCargoVersion(readFileSync("Cargo.toml", "utf8"));
  if (cargoVersion !== version) {
    throw new Error("标签版本与 Cargo.toml 中的 package.version 不一致");
  }
  return version;
}

function resolveStageVersion() {
  const releasing = process.env.RELEASE_SIGNED === "true" || process.env.RELEASE_OFFICIAL === "true";
  if (releasing) return validateVersion();
  const version = extractCargoVersion(readFileSync("Cargo.toml", "utf8"));
  if (!version) throw new Error("无法读取 Cargo.toml 中的 package.version");
  if (!stable.test(`v${version}`)) throw new Error("Cargo.toml 中的 package.version 必须为 X.Y.Z");
  return version;
}

function listReleases() {
  return JSON.parse(run("gh", ["api", `repos/${repository}/releases`, "--paginate", "--slurp"])).flat();
}

function validate({ allowSameTag = false } = {}) {
  validateVersion();
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository ?? "") || !/^[a-f\d]{40}$/.test(sha ?? "")) {
    throw new Error("缺少有效的 GitHub 仓库或提交信息");
  }
  run("git", ["merge-base", "--is-ancestor", sha, "origin/main"]);
  const tagSha = run("gh", ["api", `repos/${repository}/commits/${encodeURIComponent(tag)}`, "--jq", ".sha"]);
  if (tagSha !== sha) throw new Error("远端版本标签与构建提交不一致，禁止发布");
  const published = listReleases().filter(
    (release) => !release.draft && !release.prerelease && stable.test(release.tag_name),
  );
  if (
    published.some((release) =>
      release.tag_name === tag ? !allowSameTag : compare(tag, release.tag_name) <= 0,
    )
  ) {
    throw new Error("发布版本必须严格高于其他已发布正式版本");
  }
  console.log("版本一致、提交属于 main，且没有更高正式版或冲突的同版本发布。");
}

function fileDigest(path) {
  const bytes = readFileSync(path);
  return {
    sha256: createHash("sha256").update(bytes).digest("hex"),
    size: bytes.length,
  };
}

function resolveWix() {
  try {
    execFileSync("wix", ["--version"], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    return "wix";
  } catch {
    const userProfile = process.env.USERPROFILE ?? process.env.HOME;
    const fallback = userProfile ? join(userProfile, ".dotnet", "tools", "wix.exe") : "";
    if (fallback && existsSync(fallback)) return fallback;
    throw new Error("未找到 wix，请安装 WiX Toolset v5 及 UI/Util 扩展");
  }
}

function stageWindows(updaterPath, installerPath, version) {
  const binary = join("target", "release", "peek-panel.exe");
  if (!existsSync(binary)) throw new Error("缺少 Windows 发布构建产物 target/release/peek-panel.exe");
  const icon = resolve("assets", "icon.ico");
  if (!existsSync(icon)) throw new Error("缺少 Windows 应用图标 assets/icon.ico");
  copyFileSync(binary, updaterPath);
  run(resolveWix(), [
    "build",
    resolve("packaging", "windows", "peek-panel.wxs"),
    "-arch",
    "x64",
    "-d",
    `ProductVersion=${version}.0`,
    "-d",
    `ExePath=${resolve(binary)}`,
    "-d",
    `IconPath=${icon}`,
    "-loc",
    resolve("packaging", "windows", "zh-CN.wxl"),
    "-culture",
    "zh-CN",
    "-ext",
    "WixToolset.UI.wixext",
    "-ext",
    "WixToolset.Util.wixext",
    "-pdbtype",
    "none",
    "-out",
    resolve(installerPath),
  ]);
}

function stageMacos(updaterPath, installerPath, version) {
  const binary = join("target", "release", "peek-panel");
  if (!existsSync(binary)) throw new Error("缺少 macOS 发布构建产物 target/release/peek-panel");
  const iconSource = resolve("assets", "icon.png");
  if (!existsSync(iconSource)) throw new Error("缺少 macOS 应用图标 assets/icon.png");
  const background = resolve("packaging", "macos", "dmg-background.png");
  if (!existsSync(background)) throw new Error("缺少 macOS DMG 背景图 packaging/macos/dmg-background.png");
  const stagingRoot = resolve(releaseDirectory, ".stage-macos-arm64");
  const appDir = join(stagingRoot, "Peek Panel.app");
  const contentsDir = join(appDir, "Contents");
  const macosDir = join(contentsDir, "MacOS");
  const resourcesDir = join(contentsDir, "Resources");
  rmSync(stagingRoot, { recursive: true, force: true });
  mkdirSync(macosDir, { recursive: true });
  mkdirSync(resourcesDir, { recursive: true });
  const appBinary = join(macosDir, "peek-panel");
  copyFileSync(binary, appBinary);
  chmodSync(appBinary, 0o755);

  const iconsetDir = join(stagingRoot, "AppIcon.iconset");
  mkdirSync(iconsetDir, { recursive: true });
  const iconSizes = [
    ["icon_16x16.png", 16],
    ["icon_16x16@2x.png", 32],
    ["icon_32x32.png", 32],
    ["icon_32x32@2x.png", 64],
    ["icon_128x128.png", 128],
    ["icon_128x128@2x.png", 256],
    ["icon_256x256.png", 256],
    ["icon_256x256@2x.png", 512],
    ["icon_512x512.png", 512],
    ["icon_512x512@2x.png", 1024],
  ];
  for (const [name, size] of iconSizes) {
    run("sips", ["-z", String(size), String(size), iconSource, "--out", join(iconsetDir, name)]);
  }
  const appIconPath = join(resourcesDir, "AppIcon.icns");
  run("iconutil", ["-c", "icns", iconsetDir, "-o", appIconPath]);
  rmSync(iconsetDir, { recursive: true, force: true });

  const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>Peek Panel</string>
    <key>CFBundleExecutable</key>
    <string>peek-panel</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.kentxxq.peek-panel</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Peek Panel</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${version}</string>
    <key>CFBundleVersion</key>
    <string>${version}</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
`;
  writeFileSync(join(contentsDir, "Info.plist"), plist);
  if (existsSync("assets/icon.svg")) {
    copyFileSync("assets/icon.svg", join(resourcesDir, "icon.svg"));
  }
  // 包显示名本地化：Info.plist 保留默认 Peek Panel，随系统语言切换中文“桌贴”与英文“Peek Panel”
  const infoPlistStrings = {
    "zh-Hans.lproj": 'CFBundleDisplayName = "桌贴";\nCFBundleName = "桌贴";\n',
    "en.lproj": 'CFBundleDisplayName = "Peek Panel";\nCFBundleName = "Peek Panel";\n',
  };
  for (const [lproj, content] of Object.entries(infoPlistStrings)) {
    const lprojDir = join(resourcesDir, lproj);
    mkdirSync(lprojDir, { recursive: true });
    writeFileSync(join(lprojDir, "InfoPlist.strings"), content, "utf8");
  }

  run("codesign", ["--force", "--deep", "--sign", "-", "Peek Panel.app"], { cwd: stagingRoot });
  run("tar", ["-czf", resolve(updaterPath), "-C", stagingRoot, "Peek Panel.app"]);
  run("uvx", [
    "--from",
    "dmgbuild",
    "dmgbuild",
    "-s",
    resolve("packaging", "macos", "dmg-settings.py"),
    "-D",
    `app=${appDir}`,
    "-D",
    `icon=${appIconPath}`,
    "-D",
    `background=${background}`,
    "Peek Panel",
    resolve(installerPath),
  ]);
  rmSync(stagingRoot, { recursive: true, force: true });
}

function stage() {
  const platform = process.env.RELEASE_PLATFORM;
  if (platform !== "windows-x64" && platform !== "macos-arm64") throw new Error("不支持的发布平台");
  const releasing = process.env.RELEASE_SIGNED === "true" || process.env.RELEASE_OFFICIAL === "true";
  const version = resolveStageVersion();
  const config = releasePlatforms(version)[platform];
  mkdirSync(releaseDirectory, { recursive: true });
  rmSync(join(releaseDirectory, `${platform}.json`), { force: true });
  const assetNames = platformAssetNames(config);
  const assetPaths = assetNames.map((name) => join(releaseDirectory, name));
  for (const assetPath of assetPaths) rmSync(assetPath, { force: true });
  for (const installerAsset of config.installers) {
    if (installerAsset.toLowerCase().endsWith(".msi")) {
      rmSync(join(releaseDirectory, installerAsset.replace(/\.msi$/i, ".wixpdb")), { force: true });
    }
  }

  const [updaterPath, ...installerPaths] = assetPaths;
  if (platform === "windows-x64") {
    stageWindows(updaterPath, installerPaths[0], version);
  } else if (platform === "macos-arm64") {
    stageMacos(updaterPath, installerPaths[0], version);
  } else {
    throw new Error("不支持的发布平台");
  }

  for (const assetPath of assetPaths) {
    if (!existsSync(assetPath) || readFileSync(assetPath).length === 0) {
      throw new Error(`发布产物为空：${basename(assetPath)}`);
    }
  }
  if (!releasing) return;

  const metadata = buildPlatformMetadata({
    version,
    tag,
    sha,
    updater: {
      target: config.updater.target,
      asset: config.updater.asset,
      ...fileDigest(updaterPath),
    },
    installers: config.installers.map((asset) => ({
      asset,
      ...fileDigest(join(releaseDirectory, asset)),
    })),
  });
  writeFileSync(join(releaseDirectory, `${platform}.json`), JSON.stringify(metadata, null, 2));
}

function verifyAssets(releaseTag, assets) {
  // 按标签查询的接口只返回已发布版本，草稿必须从具有写权限的列表中读取。
  const release = listReleases().find((entry) => entry.tag_name === releaseTag);
  if (!release) throw new Error(`未找到 ${releaseTag} 的版本或草稿`);
  if (release.assets.length !== assets.length) throw new Error(`${releaseTag} 发布附件数量不一致`);
  for (const path of assets) {
    const bytes = readFileSync(path);
    const digest = `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
    if (
      !release.assets.some(
        (asset) => asset.name === basename(path) && asset.size === bytes.length && asset.digest === digest,
      )
    ) {
      throw new Error(`${releaseTag} 发布附件内容不一致，停止同步`);
    }
  }
  return release;
}

function markLatest(versionTag, versionSha) {
  const releases = listReleases();
  const versions = releases.filter((release) => !release.draft && !release.prerelease && stable.test(release.tag_name));
  const version = versions.find((release) => release.tag_name === versionTag);
  if (!version) throw new Error("未找到已公开的正式版本");
  const duplicate = releases.find((release) => release.tag_name === "latest");
  if (duplicate) {
    // 仅清理已经有完整版本存档的重复 Release，不删除 latest 标签。
    const archived = versions.some(
      (entry) =>
        entry.assets.length === duplicate.assets.length &&
        duplicate.assets.every((asset) =>
          entry.assets.some(
            (saved) =>
              saved.name === asset.name && saved.size === asset.size && saved.digest && saved.digest === asset.digest,
          ),
        ),
    );
    if (!archived) throw new Error("latest 附件尚未完整存档，停止清理重复 Release");
  }
  for (const entry of versions) {
    if (entry.tag_name !== versionTag && entry.name !== entry.tag_name) {
      run("gh", ["release", "edit", entry.tag_name, "--target", "main", "--title", entry.tag_name, "--latest=false"]);
    }
  }
  run("gh", ["release", "edit", versionTag, "--target", "main", "--title", `latest (${versionTag})`, "--latest"]);
  const ref = `repos/${repository}/git/refs/tags/latest`;
  const refs = JSON.parse(run("gh", ["api", `repos/${repository}/git/matching-refs/tags/latest`]));
  const currentRef = refs.find((entry) => entry.ref === "refs/tags/latest");
  if (currentRef) {
    if (currentRef.object.sha !== versionSha) {
      run("gh", ["api", "--method", "PATCH", ref, "-f", `sha=${versionSha}`, "-F", "force=true", "--silent"]);
    }
  } else {
    run("gh", [
      "api",
      "--method",
      "POST",
      `repos/${repository}/git/refs`,
      "-f",
      "ref=refs/tags/latest",
      "-f",
      `sha=${versionSha}`,
      "--silent",
    ]);
  }
  if (duplicate) run("gh", ["release", "delete", "latest", "--yes"]);
  const latest = JSON.parse(run("gh", ["api", `repos/${repository}/releases/latest`]));
  if (latest.tag_name !== versionTag || latest.name !== `latest (${versionTag})`) {
    throw new Error("最新版本的标记或名称不一致，请重试发布任务");
  }
}

function printInstallerPath() {
  const platform = process.argv[3];
  if (platform !== "windows-x64" && platform !== "macos-arm64") throw new Error("不支持的发布平台");
  const version = resolveStageVersion();
  const config = releasePlatforms(version)[platform];
  console.log(resolve(releaseDirectory, config.installers[0]));
}

function publish() {
  // 上传前再校验，防止构建期间已有更高版本发布；允许同版本发布任务重试同步 latest。
  validate({ allowSameTag: true });
  const version = validateVersion();
  const platformFiles = releasePlatforms(version);
  const platforms = {};
  const archiveEntries = [];
  for (const [platform, config] of Object.entries(platformFiles)) {
    const metadataPath = join(releaseDirectory, `${platform}.json`);
    if (!existsSync(metadataPath)) throw new Error(`缺少 ${platform} 平台更新产物元数据`);
    const fragment = JSON.parse(readFileSync(metadataPath, "utf8"));
    if (fragment.version !== version || fragment.tag !== tag || fragment.sha !== sha) {
      throw new Error("更新产物的版本或提交不一致");
    }

    const updater = fragment.updater;
    if (!updater || updater.target !== config.updater.target || updater.asset !== config.updater.asset) {
      throw new Error("更新产物的平台或文件名称不一致");
    }
    const updaterPath = join(releaseDirectory, config.updater.asset);
    if (!existsSync(updaterPath)) throw new Error(`缺少发布产物：${config.updater.asset}`);
    const actualUpdater = fileDigest(updaterPath);
    if (String(updater.sha256).toLowerCase() !== actualUpdater.sha256 || updater.size !== actualUpdater.size) {
      throw new Error("更新产物的大小或 SHA256 不一致");
    }
    platforms[config.updater.target] = {
      asset: updater.asset,
      url: `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(updater.asset)}`,
      sha256: actualUpdater.sha256,
      size: actualUpdater.size,
    };
    archiveEntries.push({ name: updater.asset, sha256: actualUpdater.sha256 });

    const installers = Array.isArray(fragment.installers) ? fragment.installers : [];
    if (
      installers.length !== config.installers.length ||
      new Set(installers.map((entry) => entry?.asset)).size !== installers.length
    ) {
      throw new Error(`${platform} 平台安装包元数据数量不一致`);
    }
    for (const asset of config.installers) {
      const installer = installers.find((entry) => entry?.asset === asset);
      if (!installer) throw new Error(`缺少安装包元数据：${asset}`);
      const installerPath = join(releaseDirectory, asset);
      if (!existsSync(installerPath)) throw new Error(`缺少发布产物：${asset}`);
      const actualInstaller = fileDigest(installerPath);
      if (
        String(installer.sha256).toLowerCase() !== actualInstaller.sha256 ||
        installer.size !== actualInstaller.size
      ) {
        throw new Error("安装包的大小或 SHA256 不一致");
      }
      archiveEntries.push({ name: asset, sha256: actualInstaller.sha256 });
    }
  }

  const existing = listReleases().find((release) => release.tag_name === tag);
  if (!existing) {
    const changelog = existsSync("CHANGELOG.md") ? readFileSync("CHANGELOG.md", "utf8") : "";
    const section = extractChangelogSection(changelog, tag);
    const notesFile = join(releaseDirectory, "release-notes.md");
    const noteArgs = section ? ["--notes-file", notesFile] : ["--generate-notes"];
    if (section) writeFileSync(notesFile, section);
    // 标签已校验为构建提交；target 仅用于 Release 元数据，避免旧 SHA 触发工作流权限检查。
    run("gh", ["release", "create", tag, "--verify-tag", "--target", "main", "--draft", "--title", tag, ...noteArgs]);
  }

  const notes = releaseNotesWithoutDownloads(
    JSON.parse(run("gh", ["release", "view", tag, "--json", "body"])).body,
  );
  const manifestPath = join(releaseDirectory, "latest.json");
  const pubDate = new Date(run("git", ["show", "-s", "--format=%cI", sha])).toISOString();
  writeFileSync(
    manifestPath,
    JSON.stringify(
      buildLatestManifest({
        version,
        tag,
        notes,
        pubDate,
        platforms,
      }),
      null,
      2,
    ),
  );

  const sumsPath = join(releaseDirectory, "SHA256SUMS.txt");
  writeFileSync(sumsPath, buildSha256Sums(archiveEntries));

  const archiveAssets = Object.values(platformFiles).flatMap((config) =>
    platformAssetNames(config).map((asset) => join(releaseDirectory, asset)),
  );
  const completeAssets = [...archiveAssets, sumsPath, manifestPath];
  for (const path of completeAssets) {
    if (!existsSync(path) || readFileSync(path).length === 0) throw new Error(`发布资产为空：${basename(path)}`);
  }

  // 已公开版本只校验，不覆盖；允许单独重试 latest 同步。
  if (!existing || existing.draft) {
    const notesFile = join(releaseDirectory, "release-notes.md");
    writeFileSync(notesFile, `${notes}\n\n${releaseDownloadFooter(platformFiles)}`);
    run("gh", ["release", "edit", tag, "--notes-file", notesFile]);
    run("gh", ["release", "upload", tag, ...completeAssets, "--clobber"]);
  }
  verifyAssets(tag, completeAssets);
  run("gh", ["release", "edit", tag, "--target", "main", "--draft=false", "--prerelease=false", "--latest=false"]);
  markLatest(tag, sha);
  console.log(`${tag} 已发布并显示为 latest (${tag})，latest 标签指向同一提交。`);
}

try {
  const action = { validate: () => validate(), stage, publish, "installer-path": printInstallerPath }[process.argv[2]];
  if (!action) throw new Error("未知发布操作");
  action();
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
