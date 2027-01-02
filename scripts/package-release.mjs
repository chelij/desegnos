import { chmod, copyFile, cp, mkdir, mkdtemp, readdir, readFile, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { cefBundleConfig, cefWorkerExecutable, prepareCef } from './prepare-cef.mjs';
import { runCommand } from './run.mjs';
import { signArtifact } from './sign-release.mjs';
import { toolchainEnvironment } from './toolchain.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const desktopRoot = join(root, 'crates', 'desegnos-desktop');
const iconsDir = join(desktopRoot, 'icons');

export const PRODUCT_NAME = 'Desegnos';
export const APP_IDENTIFIER = 'io.github.chelij.desegnos';
export const SHORT_DESCRIPTION = 'Desegnos website editor';

export async function workspaceVersion() {
  const cargoToml = await readFile(join(root, 'Cargo.toml'), 'utf8');
  const match = cargoToml.match(/\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m);
  if (!match) throw new Error('Could not read workspace version from Cargo.toml');
  return match[1];
}

export function resolveTargetInfo(target, platform = process.platform, arch = process.arch) {
  const targetPlatform = target
    ? (target.includes('windows') ? 'win32' : target.includes('darwin') ? 'darwin' : 'linux')
    : platform;
  const targetArch = target
    ? (target.startsWith('aarch64') ? 'aarch64' : 'x86_64')
    : (arch === 'arm64' ? 'aarch64' : 'x86_64');
  return { targetPlatform, targetArch };
}

async function directorySizeKiB(dir) {
  let total = 0;
  const entries = await readdir(dir, { withFileTypes: true });
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) total += await directorySizeKiB(full);
    else if (entry.isFile()) total += (await stat(full)).size;
  }
  return Math.max(1, Math.ceil(total / 1024));
}

function desktopEntryContent() {
  return [
    '[Desktop Entry]',
    'Type=Application',
    `Name=${PRODUCT_NAME}`,
    `Comment=${SHORT_DESCRIPTION}`,
    'Exec=desegnos %U',
    'Icon=desegnos',
    'Terminal=false',
    'Categories=Development;WebDevelopment;',
    'MimeType=application/x-desegnos;',
    `StartupWMClass=${APP_IDENTIFIER}`,
    '',
  ].join('\n');
}

function linuxMimeXmlContent() {
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">',
    '  <mime-type type="application/x-desegnos">',
    '    <comment>Desegnos project</comment>',
    '    <glob pattern="*.desegnos"/>',
    '  </mime-type>',
    '</mime-info>',
    '',
  ].join('\n');
}

async function stageLinuxRoot(stageRoot, { launcher, editor, cefDir }) {
  const usrBin = join(stageRoot, 'usr', 'bin');
  const usrLibCef = join(stageRoot, 'usr', 'lib', PRODUCT_NAME, 'cef');
  const appsDir = join(stageRoot, 'usr', 'share', 'applications');
  const mimeDir = join(stageRoot, 'usr', 'share', 'mime', 'packages');
  await mkdir(usrBin, { recursive: true });
  await mkdir(dirname(usrLibCef), { recursive: true });
  await mkdir(appsDir, { recursive: true });
  await mkdir(mimeDir, { recursive: true });

  await copyFile(launcher, join(usrBin, 'desegnos'));
  await copyFile(editor, join(usrBin, 'desegnos-gpui'));
  await chmod(join(usrBin, 'desegnos'), 0o755);
  await chmod(join(usrBin, 'desegnos-gpui'), 0o755);
  await cp(cefDir, usrLibCef, { recursive: true, verbatimSymlinks: true });
  await writeFile(join(appsDir, 'desegnos.desktop'), desktopEntryContent(), 'utf8');
  await writeFile(join(mimeDir, 'desegnos.xml'), linuxMimeXmlContent(), 'utf8');

  const iconSizes = [
    ['32x32.png', '32x32'],
    ['128x128.png', '128x128'],
    ['128x128@2x.png', '256x256@2'],
  ];
  for (const [srcName, sizeDir] of iconSizes) {
    const destDir = join(stageRoot, 'usr', 'share', 'icons', 'hicolor', sizeDir, 'apps');
    await mkdir(destDir, { recursive: true });
    await copyFile(join(iconsDir, srcName), join(destDir, 'desegnos.png'));
  }
}

async function buildLinuxDeb({ version, arch, stageRoot, bundleDir, target, run, env }) {
  const debArch = arch === 'aarch64' ? 'arm64' : 'amd64';
  const outDir = join(bundleDir, 'deb');
  await mkdir(outDir, { recursive: true });
  const debPath = join(outDir, `${PRODUCT_NAME}_${version}_${debArch}.deb`);
  const work = await mkdtemp(join(tmpdir(), 'desegnos-deb-build-'));
  try {
    const controlDir = join(work, 'control');
    await mkdir(controlDir, { recursive: true });
    const depends = cefBundleConfig('cef', target || 'x86_64-unknown-linux-gnu').linux.deb.depends;
    const installedSize = await directorySizeKiB(stageRoot);
    const control = [
      'Package: desegnos',
      `Version: ${version}`,
      `Architecture: ${debArch}`,
      `Installed-Size: ${installedSize}`,
      'Maintainer: Desegnos <releases@desegnos.dev>',
      'Section: devel',
      'Priority: optional',
      `Depends: ${depends.join(', ')}`,
      `Description: ${SHORT_DESCRIPTION}`,
      ' Native desktop website editor.',
      '',
    ].join('\n');
    await writeFile(join(controlDir, 'control'), control, 'utf8');
    await writeFile(join(work, 'debian-binary'), '2.0\n', 'utf8');
    await run('tar', ['--owner=0', '--group=0', '-czf', join(work, 'control.tar.gz'), '-C', controlDir, '.'], { cwd: work, env });
    await run('tar', ['--owner=0', '--group=0', '-czf', join(work, 'data.tar.gz'), '-C', stageRoot, '.'], { cwd: work, env });
    await rm(debPath, { force: true });
    await run('ar', ['rcs', debPath, 'debian-binary', 'control.tar.gz', 'data.tar.gz'], { cwd: work, env });
    return debPath;
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function buildLinuxRpm({ version, arch, stageRoot, bundleDir, target, run, env }) {
  const rpmArch = arch === 'aarch64' ? 'aarch64' : 'x86_64';
  const outDir = join(bundleDir, 'rpm');
  await mkdir(outDir, { recursive: true });
  const rpmPath = join(outDir, `${PRODUCT_NAME}-${version}-1.${rpmArch}.rpm`);
  const work = await mkdtemp(join(tmpdir(), 'desegnos-rpm-build-'));
  try {
    for (const sub of ['BUILD', 'RPMS', 'SOURCES', 'SPECS', 'SRPMS', 'BUILDROOT']) {
      await mkdir(join(work, sub), { recursive: true });
    }
    const requires = cefBundleConfig('cef', target || 'x86_64-unknown-linux-gnu').linux.rpm.depends;
    const spec = [
      '%define _build_id_links none',
      '%global debug_package %{nil}',
      `Name: ${PRODUCT_NAME}`,
      `Version: ${version}`,
      'Release: 1',
      `Summary: ${SHORT_DESCRIPTION}`,
      'License: Proprietary',
      'AutoReqProv: no',
      ...requires.map(dep => `Requires: ${dep}`),
      '',
      '%description',
      SHORT_DESCRIPTION,
      '',
      '%install',
      `cp -a "${stageRoot}/." "%{buildroot}/"`,
      '',
      '%files',
      '/usr/bin/desegnos',
      '/usr/bin/desegnos-gpui',
      `/usr/lib/${PRODUCT_NAME}`,
      '/usr/share/applications/desegnos.desktop',
      '/usr/share/mime/packages/desegnos.xml',
      '/usr/share/icons/hicolor/*/apps/desegnos.png',
      '',
    ].join('\n');
    const specPath = join(work, 'SPECS', 'desegnos.spec');
    await writeFile(specPath, spec, 'utf8');
    await run('rpmbuild', ['-bb', '--define', `_topdir ${work}`, '--target', rpmArch, specPath], { cwd: work, env });
    const built = join(work, 'RPMS', rpmArch, `${PRODUCT_NAME}-${version}-1.${rpmArch}.rpm`);
    await copyFile(built, rpmPath);
    return rpmPath;
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function buildLinuxAppImage({ version, arch, stageRoot, bundleDir, run, env }) {
  const appImageArch = arch === 'aarch64' ? 'aarch64' : 'amd64';
  const outDir = join(bundleDir, 'appimage');
  await mkdir(outDir, { recursive: true });
  const appImagePath = join(outDir, `${PRODUCT_NAME}_${version}_${appImageArch}.AppImage`);
  const work = await mkdtemp(join(tmpdir(), 'desegnos-appimage-build-'));
  try {
    const appDir = join(work, `${PRODUCT_NAME}.AppDir`);
    await mkdir(appDir, { recursive: true });
    await cp(stageRoot, appDir, { recursive: true, verbatimSymlinks: true });
    const appRun = [
      '#!/bin/sh',
      'HERE="$(dirname "$(readlink -f "$0")")"',
      'exec "$HERE/usr/bin/desegnos" "$@"',
      '',
    ].join('\n');
    await writeFile(join(appDir, 'AppRun'), appRun, { mode: 0o755 });
    await chmod(join(appDir, 'AppRun'), 0o755);
    await writeFile(join(appDir, 'desegnos.desktop'), desktopEntryContent(), 'utf8');
    await copyFile(join(iconsDir, '128x128@2x.png'), join(appDir, 'desegnos.png'));
    await copyFile(join(iconsDir, '128x128@2x.png'), join(appDir, '.DirIcon'));
    const tool = env.APPIMAGETOOL || 'appimagetool';
    await run(tool, [appDir, appImagePath], { cwd: work, env: { ...env, ARCH: arch, APPIMAGE_EXTRACT_AND_RUN: '1' } });
    return appImagePath;
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function buildMacBundles({ version, arch, launcher, editor, cefDir, bundleDir, run, env }) {
  const archLabel = arch === 'aarch64' ? 'aarch64' : 'x64';
  const macosDir = join(bundleDir, 'macos');
  const dmgDir = join(bundleDir, 'dmg');
  await mkdir(macosDir, { recursive: true });
  await mkdir(dmgDir, { recursive: true });

  const appPath = join(macosDir, `${PRODUCT_NAME}.app`);
  await rm(appPath, { recursive: true, force: true });
  const contents = join(appPath, 'Contents');
  const macosBin = join(contents, 'MacOS');
  const frameworks = join(contents, 'Frameworks');
  const resources = join(contents, 'Resources');
  await mkdir(macosBin, { recursive: true });
  await mkdir(frameworks, { recursive: true });
  await mkdir(resources, { recursive: true });

  await copyFile(launcher, join(macosBin, 'desegnos'));
  await copyFile(editor, join(macosBin, 'desegnos-gpui'));
  await chmod(join(macosBin, 'desegnos'), 0o755);
  await chmod(join(macosBin, 'desegnos-gpui'), 0o755);
  await copyFile(join(iconsDir, 'icon.icns'), join(resources, 'icon.icns'));
  await run('ditto', [join(cefDir, 'desegnos-cef-worker.app'), join(frameworks, 'desegnos-cef-worker.app')], { cwd: root, env });

  const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>desegnos</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundleIdentifier</key><string>${APP_IDENTIFIER}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>${PRODUCT_NAME}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
`;
  await writeFile(join(contents, 'Info.plist'), plist, 'utf8');

  const tarGzPath = join(macosDir, `${PRODUCT_NAME}_${archLabel}.app.tar.gz`);
  await run('tar', ['-czf', tarGzPath, '-C', macosDir, `${PRODUCT_NAME}.app`], { cwd: macosDir, env });

  const dmgPath = join(dmgDir, `${PRODUCT_NAME}_${version}_${archLabel}.dmg`);
  const dmgStage = await mkdtemp(join(tmpdir(), 'desegnos-dmg-'));
  try {
    await run('ditto', [appPath, join(dmgStage, `${PRODUCT_NAME}.app`)], { cwd: dmgStage, env });
    await symlink('/Applications', join(dmgStage, 'Applications'));
    await rm(dmgPath, { force: true });
    await run('hdiutil', ['create', '-volname', PRODUCT_NAME, '-srcfolder', dmgStage, '-ov', '-format', 'UDZO', dmgPath], { cwd: dmgStage, env });
  } finally {
    await rm(dmgStage, { recursive: true, force: true });
  }

  return { artifacts: [dmgPath, tarGzPath], updaterArtifacts: [tarGzPath] };
}

async function buildWindowsBundles({ version, launcher, editor, cefDir, bundleDir, run, env }) {
  const nsisDir = join(bundleDir, 'nsis');
  const msiDir = join(bundleDir, 'msi');
  await mkdir(nsisDir, { recursive: true });
  await mkdir(msiDir, { recursive: true });

  const work = await mkdtemp(join(tmpdir(), 'desegnos-win-pkg-'));
  try {
    const stage = join(work, 'stage');
    await mkdir(stage, { recursive: true });
    await copyFile(launcher, join(stage, 'desegnos.exe'));
    await copyFile(editor, join(stage, 'desegnos-gpui.exe'));
    await copyFile(join(iconsDir, 'icon.ico'), join(stage, 'icon.ico'));
    await cp(cefDir, join(stage, 'cef'), { recursive: true });

    const nsisExe = join(nsisDir, `${PRODUCT_NAME}_${version}_x64-setup.exe`);
    const nsisHooks = join(desktopRoot, 'windows', 'cef-runtime.nsh');
    const nsiScript = [
      'Unicode true',
      `Name "${PRODUCT_NAME}"`,
      `OutFile "${nsisExe}"`,
      `InstallDir "$PROGRAMFILES64\\${PRODUCT_NAME}"`,
      'RequestExecutionLevel admin',
      `!include "${nsisHooks}"`,
      'Page directory',
      'Page instfiles',
      'Section "Install"',
      '  SetOutPath "$INSTDIR"',
      `  File /r "${stage}\\*.*"`,
      '  !insertmacro NSIS_HOOK_POSTINSTALL',
      '  WriteRegStr HKCR ".desegnos" "" "Desegnos.Project"',
      '  WriteRegStr HKCR "Desegnos.Project" "" "Desegnos Project"',
      '  WriteRegStr HKCR "Desegnos.Project\\DefaultIcon" "" "$INSTDIR\\icon.ico,0"',
      '  WriteRegStr HKCR "Desegnos.Project\\shell\\open\\command" "" "$\\"$INSTDIR\\desegnos.exe$\\" $\\"%1$\\""',
      '  CreateShortCut "$SMPROGRAMS\\Desegnos.lnk" "$INSTDIR\\desegnos.exe" "" "$INSTDIR\\icon.ico"',
      '  WriteUninstaller "$INSTDIR\\Uninstall.exe"',
      'SectionEnd',
      'Section "Uninstall"',
      '  DeleteRegKey HKCR ".desegnos"',
      '  DeleteRegKey HKCR "Desegnos.Project"',
      '  Delete "$SMPROGRAMS\\Desegnos.lnk"',
      '  RMDir /r "$INSTDIR"',
      'SectionEnd',
      '',
    ].join('\r\n');
    const nsiPath = join(work, 'installer.nsi');
    await writeFile(nsiPath, nsiScript, 'utf8');
    await run('makensis', [nsiPath], { cwd: work, env });

    const msiPath = join(msiDir, `${PRODUCT_NAME}_${version}_x64_en-US.msi`);
    const cefWxs = join(desktopRoot, 'windows', 'cef-runtime.wxs');
    const heatWxs = join(work, 'files.wxs');
    await run('heat', ['dir', stage, '-cg', 'DesegnosFiles', '-dr', 'INSTALLDIR', '-gg', '-sfrag', '-srd', '-sreg', '-var', 'var.StageDir', '-out', heatWxs], { cwd: work, env });
    const mainWxs = `<?xml version="1.0" encoding="utf-8"?>
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="*" Name="${PRODUCT_NAME}" Language="1033" Version="${version}" Manufacturer="${PRODUCT_NAME}" UpgradeCode="8D3E6B42-8E1E-4D1B-A3F4-3B57B02D2A10">
    <Package InstallerVersion="500" Compressed="yes" InstallScope="perMachine" Platform="x64" />
    <MajorUpgrade DowngradeErrorMessage="A newer version of ${PRODUCT_NAME} is already installed." />
    <MediaTemplate EmbedCab="yes" />
    <Icon Id="ProductIcon" SourceFile="${join(iconsDir, 'icon.ico')}" />
    <Property Id="ARPPRODUCTICON" Value="ProductIcon" />
    <Directory Id="TARGETDIR" Name="SourceDir">
      <Directory Id="ProgramFiles64Folder">
        <Directory Id="INSTALLDIR" Name="${PRODUCT_NAME}">
          <Component Id="DesegnosFileAssociation" Guid="5F3B7D91-4A2C-4E8B-9D1A-7C6E2B4F8A19" Win64="yes">
            <RegistryValue Root="HKCR" Key=".desegnos" Value="Desegnos.Project" Type="string" KeyPath="yes" />
            <RegistryValue Root="HKCR" Key="Desegnos.Project" Value="Desegnos Project" Type="string" />
            <RegistryValue Root="HKCR" Key="Desegnos.Project\\DefaultIcon" Value="[INSTALLDIR]icon.ico,0" Type="string" />
            <RegistryValue Root="HKCR" Key="Desegnos.Project\\shell\\open\\command" Value="&quot;[INSTALLDIR]desegnos.exe&quot; &quot;%1&quot;" Type="string" />
          </Component>
        </Directory>
      </Directory>
    </Directory>
    <Feature Id="MainFeature" Title="${PRODUCT_NAME}" Level="1">
      <ComponentGroupRef Id="DesegnosFiles" />
      <ComponentRef Id="DesegnosCefRuntimeAcl" />
      <ComponentRef Id="DesegnosFileAssociation" />
    </Feature>
  </Product>
</Wix>
`;
    const mainWxsPath = join(work, 'product.wxs');
    await writeFile(mainWxsPath, mainWxs, 'utf8');
    await run('candle', ['-arch', 'x64', `-dStageDir=${stage}`, '-out', `${work}\\`, mainWxsPath, heatWxs, cefWxs], { cwd: work, env });
    await run('light', ['-o', msiPath, join(work, 'product.wixobj'), join(work, 'files.wixobj'), join(work, 'cef-runtime.wixobj')], { cwd: work, env });

    return { artifacts: [nsisExe, msiPath], updaterArtifacts: [nsisExe, msiPath] };
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

export async function packageRelease({
  target = process.env.CARGO_BUILD_TARGET,
  formats,
  allFormats = false,
  sign = false,
  skipBuild = false,
  artifactsOut,
  env = toolchainEnvironment(),
  platform = process.platform,
  arch = process.arch,
  run = (program, args, options) => runCommand(program, args, { ...options, cwd: options?.cwd ?? root }),
  prepareCefFn = prepareCef,
  signFn = signArtifact,
} = {}) {
  const buildEnv = target ? { ...env, CARGO_BUILD_TARGET: target } : env;
  const { targetPlatform, targetArch } = resolveTargetInfo(target, platform, arch);
  const metadata = JSON.parse(await run('cargo', ['metadata', '--offline', '--no-deps', '--format-version', '1'], { env: buildEnv, capture: true }));
  const releaseDir = join(metadata.target_directory, ...(target ? [target] : []), 'release');
  const cefDir = join(releaseDir, 'cef');
  const suffix = targetPlatform === 'win32' ? '.exe' : '';
  const launcher = join(releaseDir, `desegnos${suffix}`);
  const editor = join(releaseDir, `desegnos-gpui${suffix}`);
  const cefWorker = join(cefDir, cefWorkerExecutable(targetPlatform));

  if (!skipBuild) {
    await prepareCefFn({ destination: cefDir, required: true, env: buildEnv, platform: targetPlatform, arch: targetArch === 'aarch64' ? 'arm64' : 'x64' });
    await run('cargo', ['build', '--locked', '-p', 'desegnos-ui', '-p', 'desegnos-desktop', '--release', ...(target ? ['--target', target] : [])], { env: buildEnv });
  }

  const version = await workspaceVersion();
  const bundleDir = join(releaseDir, 'bundle');
  let artifacts = [];
  let updaterArtifacts = [];

  if (targetPlatform === 'linux') {
    const selected = formats ?? (allFormats ? ['deb', 'rpm', 'appimage'] : ['deb']);
    const stageRoot = await mkdtemp(join(tmpdir(), 'desegnos-linux-stage-'));
    try {
      await stageLinuxRoot(stageRoot, { launcher, editor, cefDir });
      for (const fmt of selected) {
        if (fmt === 'deb') {
          const out = await buildLinuxDeb({ version, arch: targetArch, stageRoot, bundleDir, target, run, env: buildEnv });
          artifacts.push(out);
          updaterArtifacts.push(out);
        } else if (fmt === 'rpm') {
          const out = await buildLinuxRpm({ version, arch: targetArch, stageRoot, bundleDir, target, run, env: buildEnv });
          artifacts.push(out);
          updaterArtifacts.push(out);
        } else if (fmt === 'appimage') {
          const out = await buildLinuxAppImage({ version, arch: targetArch, stageRoot, bundleDir, run, env: buildEnv });
          artifacts.push(out);
          updaterArtifacts.push(out);
        } else {
          throw new Error(`Unsupported Linux bundle format: ${fmt}`);
        }
      }
    } finally {
      await rm(stageRoot, { recursive: true, force: true });
    }
  } else if (targetPlatform === 'darwin') {
    const mac = await buildMacBundles({ version, arch: targetArch, launcher, editor, cefDir, bundleDir, run, env: buildEnv });
    artifacts = mac.artifacts;
    updaterArtifacts = mac.updaterArtifacts;
  } else if (targetPlatform === 'win32') {
    const win = await buildWindowsBundles({ version, launcher, editor, cefDir, bundleDir, run, env: buildEnv });
    artifacts = win.artifacts;
    updaterArtifacts = win.updaterArtifacts;
  }

  const signatures = [];
  if (sign) {
    for (const artifact of updaterArtifacts) {
      signatures.push(await signFn(artifact, { env: buildEnv }));
    }
  }

  const outputs = [...artifacts, ...signatures];
  if (artifactsOut) {
    await mkdir(dirname(resolve(artifactsOut)), { recursive: true });
    await writeFile(artifactsOut, outputs.length ? `${outputs.join('\n')}\n` : '', 'utf8');
  }

  return { version, releaseDir, launcher, editor, cefWorker, artifacts, updaterArtifacts, signatures, outputs };
}

const entry = process.argv[1] && resolve(process.argv[1]);
const script = fileURLToPath(import.meta.url);
if (entry && (process.platform === 'win32' ? entry.toLowerCase() === script.toLowerCase() : entry === script)) {
  const args = process.argv.slice(2);
  let target = process.env.CARGO_BUILD_TARGET;
  let formats;
  let allFormats = false;
  let sign = false;
  let skipBuild = false;
  let artifactsOut;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--target') target = args[++i];
    else if (args[i] === '--formats') formats = args[++i].split(',').filter(Boolean);
    else if (args[i] === '--all-formats') allFormats = true;
    else if (args[i] === '--sign') sign = true;
    else if (args[i] === '--skip-build') skipBuild = true;
    else if (args[i] === '--artifacts-out') artifactsOut = args[++i];
    else throw new Error(`Unknown option: ${args[i]}`);
  }
  try {
    const result = await packageRelease({ target, formats, allFormats, sign, skipBuild, artifactsOut });
    if (!artifactsOut) {
      for (const item of result.outputs) console.log(item);
    }
  } catch (error) {
    console.error(`Desegnos package: ${error.message}`);
    process.exitCode = error.exitCode ?? 1;
  }
}
