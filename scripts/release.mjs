import {
  readFileSync,
  writeFileSync,
  mkdirSync,
  copyFileSync,
  existsSync,
  rmSync,
  chmodSync,
} from "node:fs";
import { join, basename } from "node:path";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  stable,
  compare,
  extractCargoVersion,
  extractChangelogSection,
  buildLatestManifest,
  buildSha256Sums,
} from "./release-utils.mjs";

const tag = process.env.RELEASE_TAG ?? process.env.GITHUB_REF_NAME;
const repository = process.env.GITHUB_REPOSITORY;
const sha = process.env.RELEASE_SHA ?? process.env.GITHUB_SHA;
const releaseDirectory = process.env.RUNNER_TEMP
  ? join(process.env.RUNNER_TEMP, "peek-panel-release")
  : "debug/tmpfile-AI-release-stage";

const platformFiles = {
  "windows-x64": {
    target: "windows-x86_64",
    asset: "peek-panel-windows-x64.exe",
  },
  "macos-arm64": {
    target: "darwin-aarch64",
    asset: "peek-panel-macos-arm64.tar.gz",
  },
};

function releaseNotesWithoutDownloads(body) {
  return String(body ?? "")
    .replace(/\r?\n\r?\n<!-- peek-panel-downloads:start -->[\s\S]*?<!-- peek-panel-downloads:end -->/g, "")
    .trim();
}

function releaseDownloadFooter() {
  const downloadLink = (platform) =>
    `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(platformFiles[platform].asset)}`;
  return [
    "<!-- peek-panel-downloads:start -->",
    "---",
    "",
    "### 下载",
    "",
    `- Windows x64：[peek-panel-windows-x64.exe](${downloadLink("windows-x64")})`,
    `- macOS arm64：[peek-panel-macos-arm64.tar.gz](${downloadLink("macos-arm64")})`,
    "<!-- peek-panel-downloads:end -->",
  ].join("\n");
}

function run(command, args) {
  try {
    return execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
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

function stageWindows(assetPath) {
  const binary = join("target", "release", "peek-panel.exe");
  if (!existsSync(binary)) throw new Error("缺少 Windows 发布构建产物 target/release/peek-panel.exe");
  copyFileSync(binary, assetPath);
}

function stageMacos(assetPath, version) {
  const binary = join("target", "release", "peek-panel");
  if (!existsSync(binary)) throw new Error("缺少 macOS 发布构建产物 target/release/peek-panel");
  const stagingRoot = join(releaseDirectory, ".stage-macos-arm64");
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
  try {
    execFileSync("tar", ["-czf", assetPath, "-C", stagingRoot, "Peek Panel.app"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  } catch {
    throw new Error("macOS 应用包打包失败");
  }
  rmSync(stagingRoot, { recursive: true, force: true });
}

function stage() {
  const platform = process.env.RELEASE_PLATFORM;
  const config = platformFiles[platform];
  if (!config) throw new Error("不支持的发布平台");
  const releasing = process.env.RELEASE_SIGNED === "true" || process.env.RELEASE_OFFICIAL === "true";
  mkdirSync(releaseDirectory, { recursive: true });
  const assetPath = join(releaseDirectory, config.asset);
  rmSync(assetPath, { force: true });

  if (platform === "windows-x64") {
    stageWindows(assetPath);
  } else if (platform === "macos-arm64") {
    const version = releasing ? validateVersion() : extractCargoVersion(readFileSync("Cargo.toml", "utf8"));
    stageMacos(assetPath, version);
  } else {
    throw new Error("不支持的发布平台");
  }

  if (!existsSync(assetPath) || readFileSync(assetPath).length === 0) {
    throw new Error("发布产物为空");
  }
  if (!releasing) return;

  const version = validateVersion();
  const digest = fileDigest(assetPath);
  writeFileSync(
    join(releaseDirectory, `${platform}.json`),
    JSON.stringify(
      {
        version,
        tag,
        sha,
        target: config.target,
        asset: config.asset,
        sha256: digest.sha256,
        size: digest.size,
      },
      null,
      2,
    ),
  );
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

function publish() {
  // 上传前再校验，防止构建期间已有更高版本发布；允许同版本发布任务重试同步 latest。
  validate({ allowSameTag: true });
  const version = validateVersion();
  const platforms = {};
  const archiveEntries = [];
  for (const [platform, config] of Object.entries(platformFiles)) {
    const metadataPath = join(releaseDirectory, `${platform}.json`);
    if (!existsSync(metadataPath)) throw new Error(`缺少 ${platform} 平台更新产物元数据`);
    const fragment = JSON.parse(readFileSync(metadataPath, "utf8"));
    const assetPath = join(releaseDirectory, config.asset);
    if (!existsSync(assetPath)) throw new Error(`缺少发布产物：${config.asset}`);
    const actual = fileDigest(assetPath);
    if (
      fragment.version !== version ||
      fragment.tag !== tag ||
      fragment.sha !== sha ||
      fragment.target !== config.target ||
      fragment.asset !== config.asset ||
      String(fragment.sha256).toLowerCase() !== actual.sha256 ||
      fragment.size !== actual.size
    ) {
      throw new Error("更新产物的版本、平台、提交、大小或 SHA256 不一致");
    }
    platforms[config.target] = {
      asset: fragment.asset,
      url: `https://github.com/${repository}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(fragment.asset)}`,
      sha256: actual.sha256,
      size: actual.size,
    };
    archiveEntries.push({ name: fragment.asset, sha256: actual.sha256 });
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

  const archiveAssets = Object.values(platformFiles).map((config) => join(releaseDirectory, config.asset));
  const completeAssets = [...archiveAssets, sumsPath, manifestPath];
  for (const path of completeAssets) {
    if (!existsSync(path) || readFileSync(path).length === 0) throw new Error(`发布资产为空：${basename(path)}`);
  }

  // 已公开版本只校验，不覆盖；允许单独重试 latest 同步。
  if (!existing || existing.draft) {
    const notesFile = join(releaseDirectory, "release-notes.md");
    writeFileSync(notesFile, `${notes}\n\n${releaseDownloadFooter()}`);
    run("gh", ["release", "edit", tag, "--notes-file", notesFile]);
    run("gh", ["release", "upload", tag, ...completeAssets, "--clobber"]);
  }
  verifyAssets(tag, completeAssets);
  run("gh", ["release", "edit", tag, "--target", "main", "--draft=false", "--prerelease=false", "--latest=false"]);
  markLatest(tag, sha);
  console.log(`${tag} 已发布并显示为 latest (${tag})，latest 标签指向同一提交。`);
}

try {
  const action = { validate: () => validate(), stage, publish }[process.argv[2]];
  if (!action) throw new Error("未知发布操作");
  action();
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
