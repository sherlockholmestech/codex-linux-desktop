use regex::Regex;

pub fn apply_linux_window_and_shell_patches(current: &str, icon_asset: &str) -> String {
    let mut source = current.to_string();
    let window_options_needle = "...process.platform===`win32`?{autoHideMenuBar:!0}:{},";
    let icon_path_expression =
        format!("process.resourcesPath+`/../content/webview/assets/{icon_asset}`");
    let icon_path_needle = format!("icon:{icon_path_expression}");
    let window_options_replacement = format!(
        "...process.platform===`win32`||process.platform===`linux`?{{autoHideMenuBar:!0,...process.platform===`linux`?{{{icon_path_needle}}}:{{}}}}:{{}},"
    );
    if source.contains(window_options_needle) {
        source = source.replace(window_options_needle, &window_options_replacement);
    }

    let menu_needle = "process.platform===`win32`&&D.removeMenu(),";
    let menu_patch = "process.platform===`linux`&&D.setMenuBarVisibility(!1),";
    if source.contains(menu_needle) && !source.contains(menu_patch) {
        source = source.replace(menu_needle, &format!("{menu_patch}{menu_needle}"));
    }

    let set_icon_needle = ")}),D.once(`ready-to-show`,()=>{";
    let set_icon_patch = format!(
        ")}},process.platform===`linux`&&D.setIcon({icon_path_expression}),D.once(`ready-to-show`,()=>{{"
    );
    if source.contains(set_icon_needle) && !source.contains("&&D.setIcon(") {
        source = source.replace(set_icon_needle, &set_icon_patch);
    }

    source = apply_linux_background_patch(&source);
    source = apply_linux_file_manager_patch(&source);
    source = apply_linux_quit_dialog_patch(&source);
    source = apply_linux_tray_patch(&source);
    source = apply_linux_tray_interaction_patch(&source);
    apply_linux_tray_menu_patch(&source)
}

fn apply_linux_background_patch(current: &str) -> String {
    let color_regex = Regex::new(
        r"([A-Za-z_$][\w$]*)=`#00000000`,([A-Za-z_$][\w$]*)=`#000000`,([A-Za-z_$][\w$]*)=`#f9f9f9`",
    )
    .expect("valid regex");
    let Some(color_match) = color_regex.captures(current) else {
        return current.to_string();
    };
    let transparent = &color_match[1];
    let dark = &color_match[2];
    let light = &color_match[3];

    let function_regex = Regex::new(
        r"prefersDarkColors:([A-Za-z_$][\w$]*)\}\)\{return\s*([A-Za-z_$][\w$]*)===`win32`",
    )
    .expect("valid regex");
    let Some(function_match) = function_regex.captures(current) else {
        return current.to_string();
    };
    let dark_colors_param = &function_match[1];

    let needle = format!(
        "backgroundMaterial:`mica`}}:{{backgroundColor:{transparent},backgroundMaterial:null}}"
    );
    let replacement = format!(
        "backgroundMaterial:`mica`}}:process.platform===`linux`?{{backgroundColor:{dark_colors_param}?{dark}:{light},backgroundMaterial:null}}:{{backgroundColor:{transparent},backgroundMaterial:null}}"
    );
    if current.contains(&needle) {
        current.replace(&needle, &replacement)
    } else {
        current.to_string()
    }
}

fn apply_linux_file_manager_patch(current: &str) -> String {
    let file_manager_needle = "var sa=Mi({id:`fileManager`,label:`Finder`,icon:`apps/finder.png`,kind:`fileManager`,darwin:{detect:()=>`open`,args:e=>ai(e)},win32:{label:`File Explorer`,icon:`apps/file-explorer.png`,detect:ca,args:e=>ai(e),open:async({path:e})=>la(e)}});";
    let file_manager_linux_patch = "var sa=Mi({id:`fileManager`,label:`Finder`,icon:`apps/finder.png`,kind:`fileManager`,darwin:{detect:()=>`open`,args:e=>ai(e)},win32:{label:`File Explorer`,icon:`apps/file-explorer.png`,detect:ca,args:e=>ai(e),open:async({path:e})=>la(e)},linux:{label:`File Manager`,icon:`apps/file-explorer.png`,detect:()=>`linux-file-manager`,args:e=>[e],open:async({path:e})=>{let r=ua(e)??e,i=(0,a.existsSync)(r)&&(0,a.statSync)(r).isFile()?(0,t.dirname)(r):r,o=await n.shell.openPath(i);if(o)throw Error(o)}}});";

    let file_manager_id = "id:`fileManager`";
    let file_manager_end = "function ca(){";
    let Some(file_manager_start) = current.find(file_manager_id) else {
        return current.to_string();
    };
    let Some(file_manager_block_end) = current[file_manager_start..]
        .find(file_manager_end)
        .map(|index| file_manager_start + index)
    else {
        return current.to_string();
    };
    let file_manager_block = &current[file_manager_start..file_manager_block_end];
    if file_manager_block.contains("linux:{") {
        return current.to_string();
    }
    if !current.contains(file_manager_needle) {
        return current.to_string();
    }

    let patched = current.replace(file_manager_needle, file_manager_linux_patch);
    let Some(system_default_start) = patched.find("id:`systemDefault`") else {
        return current.to_string();
    };
    let Some(system_default_end) = patched[system_default_start..]
        .find("async function Wa")
        .map(|index| system_default_start + index)
    else {
        return current.to_string();
    };
    let system_default_block = &patched[system_default_start..system_default_end];
    let Some(patched_file_manager_end) = patched[file_manager_start..]
        .find(file_manager_end)
        .map(|index| file_manager_start + index)
    else {
        return current.to_string();
    };
    let patched_file_manager_block = &patched[file_manager_start..patched_file_manager_end];
    if patched_file_manager_block.contains("linux:{label:`File Manager`")
        && patched_file_manager_block.contains("detect:()=>`linux-file-manager`")
        && patched_file_manager_block.contains("n.shell.openPath(i)")
        && system_default_block.contains("linux:{detect:()=>`system-default`")
    {
        patched
    } else {
        current.to_string()
    }
}

pub fn apply_linux_quit_dialog_patch(current: &str) -> String {
    let needle = "title:`Quit ${o}?`,message:`Quit ${o}?`";
    let replacement = "title:process.platform===`linux`?o:`Quit ${o}?`,message:`Quit ${o}?`";
    if current.contains(needle) && !current.contains("title:process.platform===`linux`") {
        current.replace(needle, replacement)
    } else {
        current.to_string()
    }
}

pub fn apply_linux_tray_patch(current: &str) -> String {
    let mut patched = current.to_string();

    let create_tray_needle = "process.platform!==`win32`&&process.platform!==`darwin`?null";
    let create_tray_replacement =
        "process.platform!==`win32`&&process.platform!==`darwin`&&process.platform!==`linux`?null";
    if patched.contains(create_tray_needle) && !patched.contains("process.platform!==`linux`") {
        patched = patched.replace(create_tray_needle, create_tray_replacement);
    }

    let startup_gate_needle = "T&&oe();";
    let startup_gate_replacement = "(T||process.platform===`linux`)&&oe();";
    if patched.contains(startup_gate_needle)
        && !patched.contains("(T||process.platform===`linux`)&&oe();")
    {
        patched = patched.replace(startup_gate_needle, startup_gate_replacement);
    }

    patched
}

pub fn apply_linux_tray_interaction_patch(current: &str) -> String {
    let mut patched = current.to_string();

    let click_handlers_needle = "this.tray.on(`click`,()=>{this.onTrayButtonClick()}),this.tray.on(`right-click`,()=>{this.openNativeTrayMenu()})";
    let buggy_click_handlers_replacement = "this.tray.on(`click`,e=>{if(process.platform===`linux`&&(e?.button===`right`||e?.button===2)){this.openNativeTrayMenu();return}this.onTrayButtonClick()}),this.tray.on(`right-click`,()=>{this.openNativeTrayMenu()}),process.platform===`linux`&&this.tray.on(`mouse-up`,e=>{(e?.button===`right`||e?.button===2)&&this.openNativeTrayMenu()}),process.platform===`linux`&&this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()))";
    let click_handlers_replacement = "this.tray.on(`click`,e=>{if(process.platform===`linux`&&(e?.button===`right`||e?.button===2)){this.openNativeTrayMenu();return}this.onTrayButtonClick()}),this.tray.on(`right-click`,()=>{this.openNativeTrayMenu()}),process.platform===`linux`&&this.tray.on(`mouse-up`,e=>{(e?.button===`right`||e?.button===2)&&this.openNativeTrayMenu()})";
    if patched.contains(buggy_click_handlers_replacement) {
        patched = patched.replace(buggy_click_handlers_replacement, click_handlers_replacement);
    }
    if patched.contains(click_handlers_needle) && !patched.contains(click_handlers_replacement) {
        patched = patched.replace(click_handlers_needle, click_handlers_replacement);
    }

    let tray_threads_update_needle =
        "case`tray-menu-threads-changed`:this.trayMenuThreads=e.trayMenuThreads;return";
    let tray_threads_update_replacement = "case`tray-menu-threads-changed`:this.trayMenuThreads=e.trayMenuThreads,process.platform===`linux`&&this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()));return";
    if patched.contains(tray_threads_update_needle)
        && !patched.contains("this.trayMenuThreads=e.trayMenuThreads,process.platform===`linux`&&this.tray.setContextMenu")
    {
        patched =
            patched.replace(tray_threads_update_needle, tray_threads_update_replacement);
    }

    let popup_needle = "this.tray.popUpContextMenu(e)}";
    let popup_replacement = "process.platform===`linux`?(this.tray.setContextMenu(e),this.tray.popUpContextMenu()):this.tray.popUpContextMenu(e)}";
    if patched.contains("openNativeTrayMenu(){")
        && patched.contains(popup_needle)
        && !patched.contains(
            "process.platform===`linux`?(this.tray.setContextMenu(e),this.tray.popUpContextMenu())",
        )
    {
        patched = patched.replace(popup_needle, popup_replacement);
    }

    patched
}

pub fn apply_linux_tray_menu_patch(current: &str) -> String {
    let tray_menu_return_needle = "return[...h,...h.length>0?[{type:`separator`}]:[],{label:this.nativeIntl.formatMessage({messageId:$h,defaultMessage:eg}),click:()=>{this.onTrayMenuOpenNewThread()}},...m==null?[]:[m],{type:`separator`},{label:this.nativeIntl.formatMessage({messageId:Zh,defaultMessage:Qh,values:{appName:this.appName}}),click:()=>{this.onTrayMenuOpenMainWindow()}},{type:`separator`},{label:Cg(this.appName),click:()=>{t.app.quit()}}]}}";
    let tray_menu_return_replacement = "return process.platform===`linux`?[{label:`Copy app info: ${this.appName} ${t.app.getVersion()}`,click:()=>{t.clipboard.writeText(`${this.appName} ${t.app.getVersion()}`)}},{label:`Reload`,click:()=>{let e=t.BrowserWindow.getFocusedWindow()??t.BrowserWindow.getAllWindows()[0];e&&e.reload()}},{type:`separator`},{label:`Open ${this.appName} window`,click:()=>{this.onTrayMenuOpenMainWindow()}},{label:`Open companion window`,click:()=>{this.onTrayButtonClick()}},{type:`separator`},{label:Cg(this.appName),click:()=>{t.app.quit()}}]:[...h,...h.length>0?[{type:`separator`}]:[],{label:this.nativeIntl.formatMessage({messageId:$h,defaultMessage:eg}),click:()=>{this.onTrayMenuOpenNewThread()}},...m==null?[]:[m],{type:`separator`},{label:this.nativeIntl.formatMessage({messageId:Zh,defaultMessage:Qh,values:{appName:this.appName}}),click:()=>{this.onTrayMenuOpenMainWindow()}},{type:`separator`},{label:Cg(this.appName),click:()=>{t.app.quit()}}]}}";
    if current.contains(tray_menu_return_needle)
        && !current.contains("Copy app info: ${this.appName} ${t.app.getVersion()}")
    {
        current.replace(tray_menu_return_needle, tray_menu_return_replacement)
    } else {
        current.to_string()
    }
}

pub fn apply_linux_opaque_windows_default_patch(current: &str) -> String {
    let needle = "opaqueWindows:e?.opaqueWindows??n.opaqueWindows,semanticColors:";
    let replacement = "opaqueWindows:e?.opaqueWindows??(typeof navigator<`u`&&((navigator.userAgentData?.platform??navigator.platform??navigator.userAgent).toLowerCase().includes(`linux`))?!0:n.opaqueWindows),semanticColors:";
    if current.contains("opaqueWindows:e?.opaqueWindows??(typeof navigator<`u`&&") {
        return current.to_string();
    }
    if current.contains(needle) {
        current.replace(needle, replacement)
    } else {
        current.to_string()
    }
}
