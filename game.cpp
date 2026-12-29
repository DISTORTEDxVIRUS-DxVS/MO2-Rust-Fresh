#include <QCoreApplication>
#include <QDir>
#include <QIcon>
#include <QFile>
#include <iplugingame.h>
using namespace MOBase;

// A private game root, no registry discovery, saves, launchers or user files.
class SandboxGame final : public IPluginGame {
  Q_OBJECT
  Q_INTERFACES(MOBase::IPlugin MOBase::IPluginGame)
  Q_PLUGIN_METADATA(IID "com.tannin.ModOrganizer.PluginGame/2.0")
public:
  bool init(IOrganizer*) override { return true; }
  QString name() const override { return "MO2 Rust sandbox"; }
  QString author() const override { return "MO2 development"; }
  QString description() const override { return "Isolated virtual data folder for testing mod order"; }
  VersionInfo version() const override { return VersionInfo(0,5,0); }
  QList<PluginSetting> settings() const override { return {}; }
  QString gameName() const override { return "Rust Sandbox"; }
  QString gameShortName() const override { return "mo2sandbox"; }
  QString gameVersion() const override { return "1.0"; }
  void detectGame() override {}
  void initializeProfile(const QDir& dir, ProfileSettings) const override {
    QFile order(dir.filePath("loadorder.txt"));
    if (!order.exists()) order.open(QIODevice::WriteOnly | QIODevice::NewOnly);
  }
  std::vector<std::shared_ptr<const ISaveGame>> listSaves(QDir) const override { return {}; }
  QIcon gameIcon() const override { return {}; }
  QDir gameDirectory() const override {
    return QDir(QDir::cleanPath(QCoreApplication::applicationDirPath()+"/../Sandbox"));
  }
  QDir dataDirectory() const override { return QDir(gameDirectory().filePath("Data")); }
  QDir documentsDirectory() const override { return QDir(gameDirectory().filePath("Documents")); }
  QDir savesDirectory() const override { return QDir(gameDirectory().filePath("Saves")); }
  void setGamePath(const QString&) override {}
  bool looksValid(const QDir& dir) const override {
    return dir == gameDirectory() && dir.exists(binaryName()) && dataDirectory().exists();
  }
  bool isInstalled() const override { return looksValid(gameDirectory()); }
  QList<ExecutableForcedLoadSetting> executableForcedLoads() const override { return {}; }
  QList<ExecutableInfo> executables() const override {
    return {ExecutableInfo("Check virtual file", QFileInfo(gameDirectory(),binaryName()))};
  }
  void setGameVariant(const QString&) override {}
  QString binaryName() const override { return "ReadWinner.exe"; }
  QString getLauncherName() const override { return binaryName(); }
  int nexusGameID() const override { return 0; }
};
#include "game.moc"
