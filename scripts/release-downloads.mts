/** @param {string} body @param {{ name: string }[]} assets @param {string} repo @param {string} tag */
export function withReleaseDownloads(body, assets, repo, tag) {
  const link = (label, suffix) => {
    const asset = assets.find(({ name }) => name.endsWith(suffix));
    if (!asset) throw new Error(`Missing release download ending in ${suffix}.`);
    return `[${label}](https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(asset.name)})`;
  };
  const table = [
    "<!-- orbit-downloads:start -->",
    "## Downloads",
    "",
    "| Platform | Downloads |",
    "| --- | --- |",
    `| Windows x64 | ${link("Installer", "_x64-setup.exe")} · ${link("Portable ZIP", "_x64-portable.zip")} |`,
    `| macOS | ${link("Apple Silicon", "_arm64.dmg")} · ${link("Intel", "_x64.dmg")} |`,
    `| Linux x64 | ${link("AppImage", "_x64.AppImage")} · ${link("Debian package", "_amd64.deb")} |`,
    "<!-- orbit-downloads:end -->",
  ].join("\n");
  const previous = /<!-- orbit-downloads:start -->[\s\S]*?<!-- orbit-downloads:end -->/u;
  return previous.test(body) ? body.replace(previous, () => table) : [table, body.trim()].filter(Boolean).join("\n\n");
}
