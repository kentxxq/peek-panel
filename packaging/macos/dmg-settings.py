# dmgbuild 拖拽式安装镜像配置：左侧 Peek Panel.app，右侧 Applications 快捷方式
format = "UDZO"
files = [defines["app"]]
symlinks = {"Applications": "/Applications"}
icon = defines["icon"]
background = defines["background"]
window_rect = ((100, 100), (600, 380))
icon_size = 128
icon_locations = {"Peek Panel.app": (165, 185), "Applications": (435, 185)}
