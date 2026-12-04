on run {daemon_file, agent_file, user}

  set prefs_dir to "/Users/" & user & "/Library/Preferences/hk.deep.wofu.WofuDesk/"
  set prefs_toml to quoted form of (prefs_dir & "WofuDesk.toml")
  set prefs2_toml to quoted form of (prefs_dir & "WofuDesk2.toml")

  set sh1 to "echo " & quoted form of daemon_file & " > /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist && chown root:wheel /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist;"

  set sh2 to "echo " & quoted form of agent_file & " > /Library/LaunchAgents/hk.deep.wofu.WofuDesk_server.plist && chown root:wheel /Library/LaunchAgents/hk.deep.wofu.WofuDesk_server.plist;"

  set sh3 to "cp -rf " & prefs_toml & " /var/root/Library/Preferences/hk.deep.wofu.WofuDesk/;"

  set sh4 to "cp -rf " & prefs2_toml & " /var/root/Library/Preferences/hk.deep.wofu.WofuDesk/;"

  set sh5 to "launchctl bootout system/hk.deep.wofu.WofuDesk_service 2>/dev/null || launchctl unload -w /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist 2>/dev/null || true; launchctl bootstrap system /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist 2>/dev/null || launchctl load -w /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist;"

  set sh to sh1 & sh2 & sh3 & sh4 & sh5

  do shell script sh with prompt "WofuDesk wants to install daemon and agent" with administrator privileges
end run
