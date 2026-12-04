set sh1 to "launchctl unload -w /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist;"
set sh2 to "/bin/rm /Library/LaunchDaemons/hk.deep.wofu.WofuDesk_service.plist;"
set sh3 to "/bin/rm /Library/LaunchAgents/hk.deep.wofu.WofuDesk_server.plist;"

set sh to sh1 & sh2 & sh3
do shell script sh with prompt "WofuDesk wants to unload daemon" with administrator privileges