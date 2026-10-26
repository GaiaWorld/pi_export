use std::io::Write;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::{sync::Arc, time::Instant};

use bevy_window::{Window, WindowResolution};
use pi_bevy_ecs_extend::system_param::res::OrInitSingleResMut;
use pi_export_base::export::VertexBufferRefs;
use pi_export_base::record::{self, cmd_play_call_3d};
use pi_scene_context::pass::ResErrorRecord;
use pi_ui_render::devtools::request_right_key_element;
use pi_ui_render::resource::fragment::NodeTag;
use pi_ui_render::resource::{RenderDirty, ShareFontSheet};

use pi_world::prelude::{App, Entity, First, Insert, IntoSystemConfigs, Local, Query, SingleResMut, SystemSet, With, World, WorldPluginExtent};

use pi_async_rt::prelude::AsyncRuntime;
use pi_bevy_asset::{AssetConfig, PiAssetPlugin};
// use pi_pi_world_extend::prelude::Root;
use pi_bevy_post_process::PiPostProcessPlugin;
use pi_bevy_render_plugin::{PiRenderOptions, PiRenderPlugin, PlayState, Records, RECORD_D3_COMMAND};
use pi_flex_layout::prelude::Size;
use pi_hal::font::font::FontType;
use pi_hal::{init_load_cb, on_load, runtime::MULTI_MEDIA_RUNTIME};
#[cfg(not(target_arch = "wasm32"))]
use pi_hal::Arg;
use pi_share::{Share, ShareMutex};
use pi_ui_render::system::RunState;
// use pi_ui_render::components::user::AsImage;
// use pi_ui_render::system::draw_obj::calc_text::IsRun;
use pi_ui_render::system::system_set::UiSystemSet;
use pi_ui_render::{
    prelude::{UiPlugin, UiStage},
    resource::UserCommands,
};

#[cfg(target_arch = "wasm32")]
use pi_async_rt::rt::serial_local_compatible_wasm_runtime::{LocalTaskRunner, LocalTaskRuntime};
use pi_ui_render::system::base::node::cmd_play::{CmdNodeCreate};
use pi_winit::event::{Event, WindowEvent};
use pi_winit::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use pi_world::single_res::SingleRes;
use pi_world::system_params::SystemParam;

// wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

#[cfg(all(not(target_arch = "wasm32"), not(target_env = "msvc"), not(target_os = "android")))]
use tikv_jemallocator::Jemalloc;

#[cfg(all(not(target_arch = "wasm32"), not(target_env = "msvc"), not(target_os = "android")))]
#[global_allocator]
static GLOBAL: Jemalloc = Jemalloc;


#[cfg(all(not(target_arch = "wasm32"), not(target_env = "msvc"), not(target_os = "android")))]
#[allow(non_upper_case_globals)]
#[export_name = "malloc_conf"]
pub static malloc_conf: &[u8] = b"prof:true,prof_active:true,lg_prof_sample:19\0";

pub trait Example: 'static + Sized {
    fn setting(&mut self, _app: &mut App) {}
    fn init(&mut self, param: Param, size: (usize, usize));
    fn render(&mut self, _commands: &mut UserCommands) {}

    fn get_init_size(&self) -> Option<Size<u32>> {
        // None表示使用默认值
        None
    }
    fn font_type(&self) -> FontType { FontType::Sdf2 }
    fn record_option(&self) -> pi_bevy_render_plugin::cmd_play::TraceOption { pi_bevy_render_plugin::cmd_play::TraceOption::None }
    fn play_option(&self) -> Option<PlayOption> { None }
}

#[cfg(all(not(target_arch = "wasm32"), not(target_env = "msvc"), not(target_os = "android")))]
pub async fn get_heap() -> Result<Vec<u8>, String> {
    let mut prof_ctl = jemalloc_pprof::PROF_CTL.as_ref().unwrap().lock().await;
    require_profiling_activated(&prof_ctl)?;
    let pprof = prof_ctl
        .dump_pprof()
        .map_err(|err| err.to_string())?;
    Ok(pprof)
}

/// Checks whether jemalloc profiling is activated an returns an error response if not.
#[cfg(all(not(target_arch = "wasm32"), not(target_env = "msvc"), not(target_os = "android")))]
fn require_profiling_activated(prof_ctl: &jemalloc_pprof::JemallocProfCtl) -> Result<(), String> {
    if prof_ctl.activated() {
        Ok(())
    } else {
        Err("heap profiling not activated".to_string())
    }
}

#[cfg(target_arch = "wasm32")]
pub static mut RUNNER: std::cell::OnceCell<LocalTaskRunner<()>> = std::cell::OnceCell::new();

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
#[inline]
fn fix_asset_path(path: &str) -> String {
    let idx = match path.rfind(".astc.") {
        Some(idx) => idx,
        None => return path.to_string(),
    };
    let mut head = &path[..idx];
    loop {
        let mut stripped = false;
        for q in [".low", ".middle", ".high"] {
            if let Some(h) = head.strip_suffix(q) {
                head = h;
                stripped = true;
                break;
            }
        }
        if !stripped {
            if let Some(pos) = head.rfind('.') {
                let seg = &head[pos + 1..];
                if let Some((w, h)) = seg.split_once('x') {
                    if !w.is_empty()
                        && !h.is_empty()
                        && w.bytes().all(|b| b.is_ascii_digit())
                        && h.bytes().all(|b| b.is_ascii_digit())
                    {
                        head = &head[..pos];
                        continue;
                    }
                }
            }
            break;
        }
    }
    let mut out = String::with_capacity(path.len());
    out.push_str(head);
    out.push_str(".s3tc.");
    out.push_str(&path[idx + ".astc.".len()..]);
    out
}

#[cfg(any(target_arch = "wasm32", target_os = "android"))]
#[allow(dead_code)]
#[inline]
fn fix_asset_path(path: &str) -> String { path.to_string() }

pub fn start<T: Example + Sync + Send + 'static>(example: T) {
    let play_option = example.play_option();
    let play_option1 = play_option.clone().unwrap_or_default();
    let version = play_option1.play_version.clone();
println!("===========   ===========");
    #[cfg(not(target_arch = "wasm32"))]
    {
        match (play_option1.play_path, play_option1.play_url, play_option1.play_way.as_str()) {  
            (_, Some(url), "url") => {
                // println!("本机IP地址: {}", ip);
    
                //构建客户端
                let httpc = pi_async_httpc::AsyncHttpcBuilder::new()
                    .bind_address("0.0.0.0") // 访问(localhost之外)外网用明确的本地ip（自身ip）
                    .build()
                    .unwrap();
                let cache_path = play_option1.cache_path.clone();
                init_load_cb(Arc::new(move |module: String, _: String, hash: String, path: Vec<Arg>| {
                    if module.ends_with("file") {
                        let httpc = httpc.clone();
                        let url = url.clone();
                        let path = match &path[0] {
                            Arg::String(r) => fix_asset_path(r),
                            _ => return,
                        };
                        let version = version.clone();
                        let cache_path = cache_path.clone();
                        MULTI_MEDIA_RUNTIME
                            .spawn(async move {
                                let mut result = Vec::new();
                                let pp: String = url + "/" + path.as_str();
                                println!("=========== url: {}", pp);
                                match httpc
                                    .build_request(pp.as_str(), pi_async_httpc::AsyncHttpRequestMethod::Get)
                                    // .set_pairs(&[("login_type", "2"), ("user", "1694151132349ldxNJ")]) // 设置参数
                                    .send()
                                    .await
                                {
                                    Err(e) => {
                                        log::error!("request fail, url: {}, {:?}", pp, e);
                                        on_load(hash.parse::<u64>().unwrap(), Err(format!("request fail, url: {}", pp)));
                                    }
                                    Ok(mut resp) => {
                                        // println!("!!!!!!request time: {:?}", now.elapsed());
                                        let version = version.clone();
                                        loop {
                                            match resp.get_body().await {
                                                Err(e) => {
                                                    // log::warn!("not find file, url: {:?}, {:?}", path, e);
                                                    break;
                                                }
                                                Ok(Some(_body)) => {
                                                    result.extend_from_slice(_body.as_ref());
                                                    continue;
                                                }
                                                Ok(None) => {
                                                    if resp.get_status() == 200 {
                                                        // println!("http load file success,path: {:?}, size: {}, version: {}, cache_path: {:?}", path, result.len(), &version, cache_path);
                                                        if let Some(cache_path) = &cache_path {
                                                            let out_path =  Path::new(cache_path).join(&version).join(&path);
                                                            let capy_data = result.clone();
                                                            let _ = MULTI_MEDIA_RUNTIME
                                                                .spawn(async move {
                                                                    let res = std::fs::create_dir_all(out_path.parent().unwrap());
                                                                    println!("create_dir_all res: {:?}", res);
                                                                    let res = std::fs::write(out_path, capy_data);
                                                                    println!("write res: {:?}", res);
                                                                });
                                                        }
                                                       
                                                        on_load(hash.parse::<u64>().unwrap(), Ok(Share::new(result)));
                                                        log::debug!("load file success,path: {:?}", path);
                                                        // on_load(path.as_str(), result);
                                                    } else {
                                                        log::error!("load file fail, url: {:?}, status: {}", path, resp.get_status());
                                                        on_load(
                                                            hash.parse::<u64>().unwrap(),
                                                            Err(format!("not find file, url: {:?}, {:?}", path, resp.get_status())),
                                                        );
                                                        // log::warn!("not find file, url: {:?}, {:?}", path, resp.get_status());
                                                    }
    
                                                    // println!("!!!!!!response time: {:?}", now.elapsed());
                                                    // println!("!!!!!!peer address: {:?}", resp.get_peer_addr());
                                                    // println!("!!!!!!url: {}", resp.get_url());
                                                    // println!("!!!!!!status: {}", resp.get_status());
                                                    // println!("!!!!!!version: {}", resp.get_version());
                                                    // println!("!!!!!!headers: {:#?}", resp.to_headers());
                                                    // println!("!!!!!!body len: {:?}", resp.get_headers("content-length"));
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            })
                            .unwrap();
                    } else {
                        on_load(hash.parse::<u64>().unwrap(), Ok(Share::new(vec![])));
                    }
                }));
            }
            (Some(dir), _, _) => {
                init_load_cb(Arc::new(move |module: String, _: String, hash: String, path: Vec<Arg>| {
                    if module.ends_with("file") {
                        let dir = dir.clone();
                        let mut path = match &path[0] {
                            Arg::String(r) => fix_asset_path(r),
                            _ => return,
                        };
                        MULTI_MEDIA_RUNTIME
                            .spawn(async move {
                                let path = if path.ends_with(".gui_cmd") {
                                    let p1 = Path::new(dir.as_str()).join("gui_cmd");
                                    println!("===========P1: {:?}", p1);
                                    if path.starts_with("/") {
                                        path = path.replace("/", "");
                                    }
                                    let p2 = p1.join(path);
                                    println!("===========P1: {:?}", p2);
                                    p2
                                } else {
                                    Path::new(dir.as_str()).join(path)
                                };
                                
                                if let Ok(file) = std::fs::read(&path) {
                                    on_load(hash.parse::<u64>().unwrap(), Ok(Share::new(file)));
                                    log::info!("load file success,path: {:?}", path);
                                    // on_load(path.as_str(), file);
                                } else {
                                    on_load(hash.parse::<u64>().unwrap(), Err(format!("not find file,path: {:?}", path)));
                                    log::error!("not find file,path: {:?}", path);
                                }
                            })
                            .unwrap();
                    } else {
                        on_load(hash.parse::<u64>().unwrap(), Ok(Share::new(vec![])));
                    }
                }));
            }
            _ => {
                init_load_cb(Arc::new(move |module: String, _: String, hash: String, path: Vec<Arg>| {
                    println!("=========== module: {}, {}", module, hash);
                    if module.ends_with("file") {
                        let path = match &path[0] {
                            Arg::String(r) => fix_asset_path(r),
                            _ => panic!(""),
                        };
                        MULTI_MEDIA_RUNTIME
                            .spawn(async move {
                                if let Ok(file) = std::fs::read(path.as_str()) {
                                    on_load(hash.parse::<u64>().unwrap(), Ok(Share::new(file)));
                                    // on_load(path.as_str(), file);
                                    log::debug!("load file success,path: {:?}", path);
                                } else {
                                    on_load(hash.parse::<u64>().unwrap(), Err(format!("not find file,path: {:?}", path)));
                                    // log::warn!("not find file,path: {:?}", path);
                                }
                            })
                            .unwrap();
                    } else {
                        on_load(hash.parse::<u64>().unwrap(), Ok(Share::new(vec![])));
                    }
                }));
            }
        }
    }
    if let Some(cache_path) = &play_option1.cache_path{
        if "url" == play_option1.play_way{
            create_example(cache_path.clone(), play_option1.play_version.clone());
        }
    }
    // // let aa = pi_async_rt::rt::startup_global_time_loop(10);
    // // let current_dir = std::env::current_dir().unwrap();
    // #[cfg(not(target_arch = "wasm32"))]
    // init_load_cb(Arc::new(|path: String| {
    //     MULTI_MEDIA_RUNTIME
    //         .spawn(async move {
    //             if let Ok(dynamic_image) = std::fs::read(path.clone()) {
    //                 on_load(path.as_str(), dynamic_image);
    //             } else {
    //                 log::warn!("not find image,path: {:?}", path);
    //             }
    //         })
    //         .unwrap();
    // }));

    #[cfg(target_arch = "wasm32")]
    init_load_cb(Arc::new(|path: String| {
        log::warn!("load==============={:?}", path);
        MULTI_MEDIA_RUNTIME
            .spawn(async move {
                log::warn!("load1==============={:?}", path);
                // wasm暂时只允许加载这几张资源
                if path.as_str() == "examples/z_source/bx_lanseguanbi.s3tc.ktx" {
                    on_load(path.as_str(), Vec::from(&include_bytes!("./z_source/bx_lanseguanbi.s3tc.ktx")[..]));
                } else if path.as_str() == "examples/z_source/3675173.jpg" {
                    on_load(path.as_str(), Vec::from(&include_bytes!("./z_source/3675173.jpg")[..]));
                } else if path.as_str() == "examples/z_source/bx_lanseguanbi.png" {
                    on_load(path.as_str(), Vec::from(&include_bytes!("./z_source/bx_lanseguanbi.png")[..]));
                } else if path.as_str() == "examples/z_source/dialog_bg.png" {
                    on_load(path.as_str(), Vec::from(&include_bytes!("./z_source/dialog_bg.png")[..]));
                } else if path.as_str() == "examples/z_source/6.png" {
                    on_load(path.as_str(), Vec::from(&include_bytes!("./z_source/6.png")[..]));
                } else if path.as_str() == "examples/z_source/chouka_shitou_1.png" {
                    on_load(path.as_str(), Vec::from(&include_bytes!("./z_source/chouka_shitou_1.png")[..]));
                }
            })
            .unwrap();
    }));

    let size = example.get_init_size();
    // let mut window_plugin = bevy_window::WindowPlugin::default();


    // let event_loop: EventLoop<()> = EventLoopBuilder::new().with_any_thread(true).build();
    let event_loop = EventLoop::new();
    #[cfg(not(target_arch = "wasm32"))]
    let window = Arc::new(pi_winit::window::Window::new(&event_loop).unwrap());

    let record_option = example.record_option();
    let font_type = example.font_type();
    let exmple = Share::new(ShareMutex::new(example));
    let exmple1 = exmple.clone();

    #[cfg(target_arch = "wasm32")]
    let (window, canvas) = {
        use pi_winit::platform::web::WindowBuilderExtWebSys;
        use wasm_bindgen::JsCast;
        let canvas: wasm_bindgen::JsValue = web_sys::window().unwrap().document().unwrap().create_element("canvas").unwrap().into();
        let canvas: web_sys::HtmlCanvasElement = canvas.into();
        (
            Arc::new(
                pi_winit::window::WindowBuilder::new()
                    .with_canvas(Some(canvas.clone()))
                    .build(&event_loop)
                    .unwrap(),
            ),
            canvas,
        )
    };

    #[cfg(target_arch = "wasm32")]
    {
        // 将window中的canvas添加到dom树中
        web_sys::window()
            .and_then(|win| win.document())
            .and_then(|doc| doc.body())
            .and_then(|body| body.append_child(&web_sys::Element::from(canvas)).ok())
            .expect("couldn't append canvas to document body");

        // 初始化运行时（全局localRuntime需要初始化）
        let runner = LocalTaskRunner::new();
        let rt = runner.get_runtime();
        //非线程安全，外部保证同一时间只有一个线程在多读或单写变量
        unsafe {
            RUNNER.set(runner);
            pi_hal::runtime::MULTI_MEDIA_RUNTIME.0.set(rt.clone());
            pi_hal::runtime::RENDER_RUNTIME.0.set(rt);
        }
    }

    // // 初始化sdf的加载方法
    // if use_sdf {
    // 	log::warn!("init_load_cb1===========" );
    // 	pi_hal::font::sdf_brush::init_load_cb(Arc::new(move |key: DefaultKey, font_family: usize, chars: &[char]| {
    // 		let current_dir = current_dir.clone();
    // 		log::warn!("init_load_cb==========={:?}, {:?}", key, chars);
    // 		let chars = Vec::from(chars);
    // 		MULTI_MEDIA_RUNTIME.spawn(async move { // 这里必须异步，否则会造成死锁
    // 			let font_name = Atom::get(font_family).unwrap();
    // 			let mut result: Vec<Vec<u8>> = Vec::with_capacity(chars.len());
    // 			for char in chars.iter() {
    // 				let unicode = unsafe{transmute::<_, u32>(*char)};
    // 				let path = current_dir.join(format!("D://0_js/cdqxz_new_mult_gui_exe/dst_font/{}/_{}.bin", font_name.as_str(), unicode));
    // 				if let Ok(buffer) = std::fs::read(path.clone()) {
    // 					result.push(buffer);
    // 				} else {
    // 					panic!("not find sdf font,path: {:?}", path);
    // 				}
    // 			}
    // 			log::warn!("onload==========={:?}, {:?}, {:?}", key, chars, result.len());
    // 			pi_hal::font::sdf_brush::on_load(key, result);
    // 		}).unwrap();
    // 	}));
    // }
    let mut last_x = 0.0;
    let mut last_y = 0.0;
    let mut app = App::new();
    let mut is_init = false;
    event_loop.run(move |event, _, control_flow| {
        match event {
            Event::MainEventsCleared => {
                window.request_redraw();
            }
            Event::WindowEvent {
                event: WindowEvent::CursorMoved {  position,  ..},
                ..
            } => {
                last_x = position.x as f32;
                last_y = position.y as f32;
            }
            Event::WindowEvent {
                event: WindowEvent::MouseInput {  state, button,  ..},
                ..
            } => {
                if let pi_winit::event::ElementState::Released = state {
                    if let pi_winit::event::MouseButton::Right = button {
                        println!("============= request_right_key_element: {:?}", (last_x, last_y));
                        request_right_key_element(last_x, last_y);
                    }
                }
            }
            Event::RedrawRequested(_) => {
                if !is_init {
                    return;
                }
                // 设置渲染脏
                if let Some(play_option) = app.world.get_single_res::<PlayOption>(){
                    if play_option.render_debug {
                        if let Some(render_dirty) = app.world.get_single_res_mut::<RenderDirty>() {
                            render_dirty.0 = true;
                        }
                    }
                } else {
                    if let Some(render_dirty) = app.world.get_single_res_mut::<RenderDirty>() {
                        render_dirty.0 = true;
                    }
                }
                // log::error!("Run...");
                #[cfg(not(target_arch = "wasm32"))]
                app.run();

                
            let g = app.world.get_single_res::<pi_bevy_render_plugin::PiRenderGraph>().unwrap();
	        g.dump_graphviz();
            g.dump_toop_graphviz();

                #[cfg(target_arch = "wasm32")]
                {
                    // 资源运行时
                    let rt = unsafe { RUNNER.get().unwrap() };
                    while pi_hal::runtime::RENDER_RUNTIME.len() > 0 {
                        rt.poll();
                        rt.run_once();
                    }
                    app.run();
                }
            }
            // kjhuijh
            Event::Resumed => {
                if is_init {
                    return;
                }
                is_init = true;
                let (width, height) = if let Some(size) = size {
                    // window_plugin.window.width = size.width as f32;
                    // window_plugin.window.height = size.height as f32;
                    (size.width, size.height)
                } else {
                    // #[cfg(not(target_arch = "wasm32"))] {
                    // let size = window.inner_size();
                    //     (size.width, size.height)
                    // }
            
                    // #[cfg(target_arch = "wasm32")]
                    #[cfg(target_os = "android")]
                    {
                        let size = window.inner_size();
                        (size.width, size.height)
                    }
                    

                    #[cfg(not(target_os = "android"))]
                    {(1080, 720)}
                };
                
                init(width, height, &mut app, window.clone());
                app.world.insert_single_res(RunState::MATRIX);
                
                #[cfg(not(target_arch = "wasm32"))]
                {
                app.add_plugins(pi_bevy_render_plugin::spector::PluginSpector); // 开启开发工具
                app.add_plugins(pi_ui_render::devtools::PluginSpectorUI); // 开启开发工具
                }

                if let Some(play_option) = &play_option {
                    app.world.insert_single_res(play_option.clone());
                }

                app.add_plugins(UiPlugin {
                    cmd_trace: record_option,
                    font_type,
                });
                exmple1.lock().unwrap().setting(&mut app);

                match record_option {
                    pi_bevy_render_plugin::cmd_play::TraceOption::None => (),
                    pi_bevy_render_plugin::cmd_play::TraceOption::Record => {
                        app.add_system(UiStage, record_cmd_to_file.in_set(UiSystemSet::NextSetting));
                    }
                    pi_bevy_render_plugin::cmd_play::TraceOption::Play => {
                        use pi_bevy_render_plugin::{sys_cmd_replay, StageCMDTrace};

                        app.add_system(First, setting_next_record.in_set(StageCMDTrace::Trace).before(sys_cmd_replay));
                    }
                }
                let exmple2 = exmple1.clone();
                let exmple3 = exmple1.clone();

                let exmple_run = move |mut commands: SingleResMut<UserCommands>| {
                    // log::warn!("zzzzzzzzzzzzzzzzzzzzzzzzbbbbbb");
                    exmple2.lock().unwrap().render(&mut commands);
                };
                app.add_system(First, exmple_run).add_startup_system(First, move |param: Param| {
                    exmple3.lock().unwrap().init(param, (width as usize, height as usize));
                });

                
                {
                    use pi_bevy_render_plugin::FrameDataPrepare;
                    use pi_bevy_render_plugin::GraphBuild;
                    use pi_scene_shell::prelude::WorldResourceTemp;
                    use pi_scene_shell::prelude::AppResourceTemp;
                    use pi_scene_shell::run_stage::EngineCustomPlugins;
                    use pi_world::prelude::IntoSystemConfigs;
                    use pi_export_base::asset::sys_screen_with_postprocess;
                    use pi_export_base::record::Records3D;
                    use pi_export_base::export::sys_vertex_buffer;

                    if app.world.get_resource::<pi_scene_shell::prelude::AssetMgrConfigs>().is_none() {
                        app.insert_resource(pi_scene_shell::prelude::AssetMgrConfigs::default());
                    }
                    
                    if app.world.get_resource::<pi_bevy_render_plugin::render_cross::CrossRenderDrawListEntities>().is_none() {
                        app.insert_resource(pi_bevy_render_plugin::render_cross::CrossRenderDrawListEntities::default());
                    }
                    let param = [1, 1, 0, 0, 0, 0, 0, 0, 1024 * 64, 0, 0, 1, 1000, 2048];
                    let engineplugins = EngineCustomPlugins::new(&param);
                    app.insert_resource(engineplugins);

                    app.insert_resource(Records3D::default());

                    pi_3d::PluginBundleDefault::add(&mut app);
                    app
                        .add_plugins(pi_node_materials::PluginNodeMaterialSimple)
                        .add_plugins(pi_scene_context::shadow::PluginShadowGenerator)
                        .add_plugins(pi_node_materials::prelude::PluginShadowMapping)
                        .add_plugins(pi_mesh_builder::cube::PluginCubeBuilder)
                        .add_plugins(pi_mesh_builder::quad::PluginQuadBuilder)
                        .add_plugins(pi_particle_system::PluginParticleSystem)
                        .add_plugins(pi_gltf2_load::PluginGLTF2Res)
                        .add_plugins(pi_trail_renderer::PluginTrail)
                        ;

                    app.insert_resource(VertexBufferRefs::default());
                    app.add_systems(
                        pi_world::schedule::Update,
                        sys_vertex_buffer.in_set(pi_scene_shell::prelude::ERunStageChap::New)
                    );
                    app.add_systems(
                        pi_world::schedule::Update,
                        pi_scene_context::prelude::sys_state_transform.in_set(pi_scene_shell::prelude::ERunStageChap::StateCheck)
                    );
                    app.add_systems(
                        pi_world::schedule::Update,
                        p3d_errors.in_set(pi_scene_shell::prelude::ERunStageChap::StateCheck)
                    );
                    app.add_systems(
                        pi_world::schedule::PreUpdate,
                        sys_screen_with_postprocess.in_set(FrameDataPrepare).before(GraphBuild)
                    );

                    app.add_system(pi_world::schedule::Update, pi_3d::sys_info_error);
                    let records  = app.world.get_resource_mut::<Records>().unwrap();
                    records.palycalls.insert(RECORD_D3_COMMAND, cmd_play_call_3d);
                    
                    app.add_plugins(pi_3d::spector::PluginSpector3D); // 开启开发工具
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    });

}
#[derive(Debug, Clone, Hash, SystemSet, PartialEq, Eq)]
pub struct ExampleSet;

pub struct PreFrameTime(pub Arc<ShareMutex<Instant>>);
pub struct FrameStartTime(pub Instant);
impl Default for FrameStartTime {
    fn default() -> Self { Self(Instant::now()) }
}

impl Default for PreFrameTime {
    fn default() -> Self { Self(Arc::new(ShareMutex::new(Instant::now()))) }
}

#[cfg(not(target_arch = "wasm32"))]
pub struct ReplayWindow(pub Arc<pi_winit::window::Window>);

#[cfg(not(target_arch = "wasm32"))]
unsafe impl Send for ReplayWindow {}

#[cfg(not(target_arch = "wasm32"))]
unsafe impl Sync for ReplayWindow {}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct ReplayRoot(pub Option<Entity>);

#[cfg(not(target_arch = "wasm32"))]
fn find_viewport(records: &[pi_bevy_render_plugin::Record]) -> Option<(Entity, u32, u32)> {
    for record in records.iter() {
        for (key, data) in record.cmds.iter() {
            if *key != pi_bevy_render_plugin::RECORD_UI_COMMAND {
                continue;
            }
            let ui = match postcard::from_bytes::<pi_ui_render::system::base::node::cmd_play::UIRecord>(data) {
                Ok(ui) => ui,
                Err(_) => continue,
            };
            for command in ui.other_commands_list.iter() {
                if let pi_ui_render::resource::CmdType::NodeCmdViewport(viewport) = command {
                    let width = (viewport.0.0.maxs.x - viewport.0.0.mins.x).round();
                    let height = (viewport.0.0.maxs.y - viewport.0.0.mins.y).round();
                    if width > 0.0 && height > 0.0 {
                        return Some((viewport.1, width as u32, height as u32));
                    }
                }
            }
        }
    }
    None
}

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "android")))]
fn fit_window(window: &pi_winit::window::Window, width: u32, height: u32) -> Option<(u32, u32)> {
    let monitor = window.current_monitor()?;
    let size = monitor.size();
    let max_width = (size.width as f32 * 0.9) as u32;
    let max_height = (size.height as f32 * 0.9) as u32;
    let scale = (max_width as f32 / width as f32)
        .min(max_height as f32 / height as f32)
        .min(1.0);
    let w = ((width as f32 * scale) as u32).max(1);
    let h = ((height as f32 * scale) as u32).max(1);
    Some((w, h))
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_window_size(world: &mut World, records: &[pi_bevy_render_plugin::Record]) {
    let (recorded_root, width, height) = match find_viewport(records) {
        Some(size) => size,
        None => return,
    };
    match world.get_single_res_mut::<ReplayRoot>() {
        Some(mut root) => root.0 = Some(recorded_root),
        None => {
            world.insert_single_res(ReplayRoot(Some(recorded_root)));
        }
    }
    let window = match world.get_single_res::<ReplayWindow>() {
        Some(window) => window.0.clone(),
        None => return,
    };
    let current = window.inner_size();
    #[cfg(not(target_os = "android"))]
    let target = match fit_window(&window, width, height) {
        Some(size) => size,
        None => (current.width, current.height),
    };
    #[cfg(target_os = "android")]
    let target = (width, height);
    let (target_width, target_height) = target;
    if let Some(mut play_state) = world.get_single_res_mut::<pi_bevy_render_plugin::PlayState>() {
        play_state.view_port = Some(vec![target_width as f32, target_height as f32]);
    }
    #[cfg(not(target_os = "android"))]
    {
        if current.width == target_width && current.height == target_height {
            return;
        }
        log::warn!(
            "replay viewport: {:?}, window: {:?} -> {:?}",
            (width, height),
            (current.width, current.height),
            (target_width, target_height)
        );
        window.set_inner_size(pi_winit::dpi::PhysicalSize::new(target_width, target_height));
    }
    #[cfg(target_os = "android")]
    let _ = (current, target_width, target_height);
}

#[cfg(not(target_arch = "wasm32"))]
fn sys_sync_window_resolution(
    replay_window: SingleRes<ReplayWindow>,
    mut windows: Query<&'static mut Window, With<bevy_window::PrimaryWindow>>,
) {
    let size = replay_window.0.inner_size();
    for mut window in windows.iter_mut() {
        if window.resolution.physical_width() != size.width
            || window.resolution.physical_height() != size.height
        {
            window.resolution.set_physical_resolution(size.width, size.height);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn sys_sync_replay_viewport(
    root: Option<SingleRes<ReplayRoot>>,
    play_state: SingleRes<pi_bevy_render_plugin::PlayState>,
    window: Option<SingleRes<pi_bevy_render_plugin::PiRenderWindow>>,
    mut query: Query<(
        &'static pi_ui_render::components::user::Size,
        &'static mut pi_ui_render::components::user::Viewport,
        &'static mut pi_ui_render::components::user::Transform,
    )>,
) {
    let recorded_root = match root.and_then(|r| r.0) {
        Some(root) => root,
        None => return,
    };
    let node = match play_state.node_map.get(&recorded_root) {
        Some(node) => *node,
        None => return,
    };
    let (width, height) = match window {
        Some(window) if window.width > 0 && window.height > 0 => (window.width, window.height),
        _ => match play_state.view_port.as_ref() {
            Some(v) if v.len() >= 2 && v[0] > 0.0 && v[1] > 0.0 => (v[0] as u32, v[1] as u32),
            _ => return,
        },
    };
    let (size, mut view_port, mut transform) = match query.get_mut(node) {
        Ok(value) => value,
        Err(_) => return,
    };
    let (design_width, design_height) = match (size.width, size.height) {
        (pi_flex_layout::style::Dimension::Points(w), pi_flex_layout::style::Dimension::Points(h))
            if w > 0.0 && h > 0.0 => (w, h),
        _ => return,
    };
    let view_width = width as f32;
    let view_height = height as f32;
    let scale_x = view_width / design_width;
    let scale_y = view_height / design_height;
    let view_ok = view_port.0.mins.x == 0.0
        && view_port.0.mins.y == 0.0
        && view_port.0.maxs.x == view_width
        && view_port.0.maxs.y == view_height;
    let scale_ok = match transform.all_transform.transform.as_slice() {
        [pi_style::style::TransformFunc::Scale(x, y)] => {
            (*x - scale_x).abs() < 0.000001 && (*y - scale_y).abs() < 0.000001
        }
        _ => false,
    };
    let origin_ok = match transform.origin {
        pi_style::style::TransformOrigin::XY(
            pi_style::style::LengthUnit::Pixel(x),
            pi_style::style::LengthUnit::Pixel(y),
        ) => x == 0.0 && y == 0.0,
        _ => false,
    };
    if view_ok && scale_ok && origin_ok {
        return;
    }
    if !view_ok {
        view_port.0 = pi_style::style::Aabb2::new(
            pi_ui_render::components::user::Point2::new(0.0, 0.0),
            pi_ui_render::components::user::Point2::new(view_width, view_height),
        );
    }
    if !(scale_ok && origin_ok) {
        transform.all_transform = Default::default();
        transform.add_func(pi_style::style::TransformFunc::Scale(scale_x, scale_y));
        transform.origin = pi_style::style::TransformOrigin::XY(
            pi_style::style::LengthUnit::Pixel(0.0),
            pi_style::style::LengthUnit::Pixel(0.0),
        );
    }
}

pub fn init(width: u32, height: u32, app: &mut App, w: Arc<pi_winit::window::Window>) {
    #[cfg(not(target_arch = "wasm32"))]
    app.world.insert_single_res(ReplayWindow(w.clone()));
    #[cfg(not(target_arch = "wasm32"))]
    app.add_system(First, sys_sync_window_resolution);
    #[cfg(not(target_arch = "wasm32"))]
    app.add_system(UiStage, sys_sync_replay_viewport.in_set(UiSystemSet::NextSetting));
    // let event_loop =  EventLoopBuilder::new().with_any_thread(true).build();
    // let window = winit::window::Window::new(&event_loop).unwrap();
    // window.set_inner_size(PhysicalSize {width, height});
    let mut window = Window::default();
    window.resolution = WindowResolution::new(width as f32, height as f32);
    println!("window========={:?}, {:?}", width, height);
    let mut window_plugin = bevy_window::WindowPlugin::default();
    // window_plugin.primary_window = Some(window);
    window_plugin.primary_window = None;

    let mut o = PiRenderOptions::default();

    // #[cfg(not(target_os = "android"))]
    // match std::env::var("GL") {
    //     Ok(r) if r == "opengl" => {
    //         o.present_mode = wgpu::PresentMode::Fifo;
    //         o.backends = wgpu::Backends::GL;
    //     }
    //     _ => {
    //         // o.present_mode = wgpu::PresentMode::Fifo;
    //         // o.backends = wgpu::Backends::GL;
    //         o.present_mode = wgpu::PresentMode::Mailbox;
    //         o.backends = wgpu::Backends::VULKAN;
    //     }
    // };
    // #[cfg(target_os = "android")]
    {
        o.present_mode = wgpu::PresentMode::Fifo;
        o.backends = wgpu::Backends::GL;
    }
    // o.present_mode = wgpu::PresentMode::Fifo;
    // o.backends = wgpu::Backends::GL;

    // o.present_mode = wgpu::PresentMode::Mailbox;
    // o.backends = wgpu::Backends::VULKAN;

    app.world.insert_single_res(o);

    // app.world.insert_single_res(IsRun(true));

    let filter = match std::env::var("RUST_LOG") {
        Ok(r) => r,
        Err(_) => "info,wgpu=warn,naga_warn".to_string(),
    };
    println!("filter========={:?}", filter);

    // let level = match std::env::var("RUST_LOG") {
    // 	Ok(r) => match r.as_str() {
    // 		"trace" => bevy_log::Level::TRACE,
    // 		"info" => bevy_log::Level::INFO,
    // 		"warn" => bevy_log::Level::WARN,
    // 		"error" => bevy_log::Level::ERROR,
    // 		_ => bevy_log::Level::INFO
    // 	},
    // 	Err(_) => bevy_log::Level::INFO,
    // };

    #[cfg(not(target_os = "android"))]
    app.add_plugins(pi_bevy_log::LogPlugin::<Vec<u8>> {
        filter,
        level: LOG_LEVEL.clone(),
        chrome_write: None,
    });
    // .add_plugins(bevy_a11y::AccessibilityPlugin)
    // .add_plugins(bevy_input::InputPlugin::default())
    app.add_plugins(window_plugin)
    // .add_plugins(WinitPlugin::default())
    .add_plugins(pi_bevy_winit_window::WinitPlugin::new(w).with_size(width, height))
    .add_plugins(PiAssetPlugin {
        total_capacity: 1024 * 1024 * 1024,
        asset_config: AssetConfig::default(),
        allocator: None,
        collect_interval: 5000,
    })
    // .add_plugins(WorldInspectorPlugin::new())
    .add_plugins(PiRenderPlugin::default())
    .add_plugins(PiPostProcessPlugin);

	app.add_plugins(pi_bevy_render_plugin::cmd_play::GlobalCmdTracePlugin { option: pi_bevy_render_plugin::cmd_play::TraceOption::Play });

}

pub fn p3d_errors(
    mut error_record: SingleResMut<ResErrorRecord>
) {
    error_record.1 = true;
    let mut idx = 0;
    error_record.0.drain(..).for_each(|v| {
        // log::error!("Err: {:?}", v);
    });
}

pub struct NextState {
    file_index: usize,
    is_end: bool,
}

impl Default for NextState {
    fn default() -> Self {
        NextState {
            file_index: 0,
            // play_version: "performance",
            // play_version: "test",
            // play_path: "D://0_js/cdqxz_new_mult_gui_exe/dst",
            // play_path: "D://0_js/cdqxz_new_gui_exe/dst",
            // cmd_path: Some("D://0_rust/pi_export/crates/gui/examples/cmd_play/source/cmds"),
            is_end: false,
        }
    }
}

// 将record写入文件
pub fn record_cmd_to_file(mut records: SingleResMut<Records>) {
    use std::path::Path;
    if records.list.len() == 0 && records.run_state.len() == 0 {
        return;
    }
    let r = records.bin();
    // log::warn!("record============={:?}", &*records);
    std::fs::write(Path::new("examples/a_cmd_play/source/cmds/").join("cmd_local_0.gui_cmd"), r).unwrap();
    records.clear()
}

// 设置下一条记录
pub fn setting_next_record(world: &mut World, mut local_state: Local<NextState>) {
    use tracing_subscriber::fmt::format;
    let play_option = (*world.get_single_res::<PlayOption>().unwrap()).clone();
    let local_state = &mut *local_state;
    if local_state.is_end {
        let play_state = world.get_single_res_mut::<PlayState>().unwrap();
        #[cfg(all(not(target_arch = "wasm32"), not(target_env = "msvc"), not(target_os = "android")))] 
        if play_option.jemalloc && !play_state.is_running && (
        local_state.file_index == 50 
        || local_state.file_index == 100
        || local_state.file_index == 200
        || local_state.file_index == 500
        || local_state.file_index == 1000
        || local_state.file_index == 1500
        || local_state.file_index == 2000) {
            use pi_async_rt::prelude::AsyncRuntimeExt;
            let file_index = local_state.file_index;
            let _ = pi_hal::runtime::MULTI_MEDIA_RUNTIME.block_on(async move {
                let r = get_heap().await.unwrap();
                std::fs::write(format!("heap{:?}.pb.gz", file_index).as_str(), r).unwrap();
            });
        }

       if play_option.play_mod == PlayMod::RepeatLast {       
            if !play_state.is_running {
                play_state.is_running = true;
                play_state.next_reord_index = 0;
                play_state.next_state_index = 0;
                play_state.cur_frame_count = 0;
                play_state.speed = play_option.speed; 

                let record: &mut pi_world::single_res::TickRes<Records> = world.get_single_res_mut::<Records>().unwrap();
                
                record.cur_frame_count = 0;

                local_state.file_index += 1;
                if local_state.file_index % 50 == 0 {
                    log::warn!("heap===={:?}", (local_state.file_index, world.len()));
                }
            }
       } else if !play_state.is_running {
            local_state.file_index += 1;
            // if local_state.file_index % 50 == 0 {
            //     log::warn!("heap===={:?}", (local_state.file_index, world.len()));
            // }
       }

        return;
    }

    setting(&mut local_state.file_index, world, &mut local_state.is_end, &play_option);
}

fn setting(file_index1: &mut usize, world: &mut World, is_end: &mut bool, play_option: &PlayOption) {
    use std::mem::transmute;

    use pi_world::system::TypeInfo;

    let mut file_index = *file_index1;
    let play_state = world.get_single_res::<PlayState>();
    if let Some(r) = play_state {
        if r.is_running {
            return;
        } else {
            let path =
                play_option.cmd_path.clone() + "/cmd_" + play_option.play_version.as_str() + "_" + file_index.to_string().as_str() + ".gui_cmd";
            // let path = Path::new(play_option.cmd_path.as_str()).join(("cmd_".to_string() + play_option.play_version.as_str() + "_" + file_index.to_string().as_str() + ".gui_cmd").as_str());
            if file_index > play_option.max_index {
                if !*is_end {
                    log::warn!("play end, {:?}", path);
                    // world.insert_single_res(IsRun(true)); // 屏蔽所有节点运行
                }
                *is_end = true;
                return;
            }
            let world: &'static mut World = unsafe { transmute(world) };
            let file_index1: &'static mut usize = unsafe { transmute(file_index1) };
            let is_end: &'static mut bool = unsafe { transmute(is_end) };
            let speed = play_option.speed;
            let path1 = path.clone();

            use pi_async_rt::prelude::AsyncRuntimeExt;
            let _ = pi_hal::runtime::MULTI_MEDIA_RUNTIME.block_on(async move {
                match pi_hal::file::load_from_url(&pi_atom::Atom::from(path)).await {
                    Ok(bin) => {
                        use pi_bevy_render_plugin::Record;

                        match postcard::from_bytes::<Vec<Record>>(&bin) {
                            Ok(r) => {
                                world.or_register_single_res(TypeInfo::of::<Records>());
                                log::warn!("parse cmd================ {:?}", (r.len()));
                                #[cfg(not(target_arch = "wasm32"))]
                                sync_window_size(world, &r);
                                // for i in r.iter() {
                                //     log::warn!("parse cmd================ {:?}", (i.frame_index, i.cmds.len(), i.entities.len(), &i.entities));
                                // }
                                world.get_single_res_mut::<Records>().unwrap().list = r;
                                // 重设播放状态
                                let play_state = world.get_single_res_mut::<PlayState>().unwrap();
                                play_state.is_running = true;
                                play_state.next_reord_index = 0;
                                play_state.next_state_index = 0;
                                play_state.cur_frame_count = 0;
                                play_state.speed = speed;
                            }
                            Err(e) => {
                                *is_end = true;
                                log::warn!("parse fail================{:?}, {:?}", e, bin.len());
                            }
                        }
                        file_index += 1;
                        *file_index1 = file_index;
                    }
                    Err(e) => {
                        log::error!("load cmd fail, path: {:?}, {:?}", path1, e);
                        *is_end = true;
                        return;
                    }
                }
            });
        }
    }
    return;
}

#[derive(SystemParam)]
pub struct Param<'w> {
    pub insert: Insert<'w, ()>,
    pub play_state: OrInitSingleResMut<'w, PlayState>,
    pub creates: OrInitSingleResMut<'w, CmdNodeCreate>,
    pub user_cmd: OrInitSingleResMut<'w, UserCommands>,
    pub font_sheet: Option<SingleRes<'w, ShareFontSheet>>,
    pub play_option: Option<SingleRes<'w, PlayOption>>,
}

impl Deref for Param<'_> {
    type Target = UserCommands;

    fn deref(&self) -> &Self::Target { &**self.user_cmd }
}

impl DerefMut for Param<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut **self.user_cmd }
}

impl Param<'_> {
    pub fn spawn(&mut self, tag: NodeTag) -> Entity {
        let r = self.insert.insert(());
        self.user_cmd.init_node(r, tag);
        {
            self.creates.0.push(r);
        }

        r
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlayOption {
    pub play_path: Option<String>,
    pub play_url: Option<String>,
    pub play_way: String, // "path" or "url"
    pub play_version: String,
    pub cmd_path: String,
    pub max_index: usize,
    pub speed: f32,
    pub jemalloc: bool,
    pub play_mod: PlayMod,
    pub render_debug: bool,
    pub cache_path: Option<String>
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlayMod {
    #[default]
    Normal,
    RepeatLast,
}

pub const LOG_LEVEL: tracing::Level = tracing::Level::WARN;

fn create_example(cache_path: String, version: String){
    let file_name = format!("test{}.rs",version);
    let path = Path::new(&cache_path).join("src");
    let r = std::fs::write(path.join(&file_name), format!("
use crate::framework::{{Example, Param, PlayMod}};
use pi_bevy_render_plugin::TraceOption;
use pi_flex_layout::prelude::Size;
use pi_ui_render::resource::UserCommands;

#[test]
fn test() {{ 
    let _ = std::env::set_current_dir(std::env::current_dir().unwrap().join(\"{}\"));
    crate::framework::start(ExampleCommonPlay) 
}}

pub struct ExampleCommonPlay;

impl Example for ExampleCommonPlay {{
    fn get_init_size(&self) -> Option<Size<u32>> {{
        // None表示使用默认值
        // Some(Size {{ width: 1080, height: 2160 }})
        #[cfg(not(target_os = \"android\"))]
		let r = Some(Size {{ width: 669, height: 919 }});
        #[cfg(target_os = \"android\")]
        let r = None;
        r
        // None
    }}

    fn init(&mut self, mut _world: Param, size: (usize, usize)) {{   
        println!(\"view_port:{{:?}}\", size);
    }}

    fn render(&mut self, _cmd: &mut UserCommands) {{  }}

    fn record_option(&self) -> TraceOption {{ TraceOption::Play }}

    fn play_option(&self) -> Option<crate::framework::PlayOption> {{
		Some(crate::framework::PlayOption {{
			play_path: Some(\"./\".to_string()),
			play_version: \"{}\".to_string(),
    		cmd_path: \"\".to_string(),
            max_index: 1,
            speed: 0.1,
            play_url: None,
            play_way: \"file\".to_string(),
            jemalloc: false,
            play_mod: PlayMod::Normal,
            render_debug: true,
            cache_path: None
		}})
	}}
}}", version, version));
    println!("create {}: {:?}", file_name, r);
    let mut file = std::fs::OpenOptions::new()
        .append(true)    // 追加模式
        .create(true)    // 如果文件不存在则创建
        .open(path.join("lib.rs")).unwrap();
    let r = writeln!(file, "pub mod test{};", version);
    // writeln!(file, "这是另一行内容")?;
    // let mut r = std::fs::write(path.join("lib.rs"), format!("pub mod {};\n", file_name).as_bytes());
    // let r = r.write(format!("pub mod {};\n", file_name).as_bytes());
    println!("======= write libs: {:?}", r);
}

#[cfg(test)]
mod diag_tests {
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    #[test]
    fn fix_asset_path_map() {
        use super::fix_asset_path;
        assert_eq!(fix_asset_path("psd/ui/52562350.10x10.low.astc.ktx"), "psd/ui/52562350.s3tc.ktx");
        assert_eq!(fix_asset_path("psd/app_i/4194540046.thumb.12x12.astc.ktx"), "psd/app_i/4194540046.thumb.s3tc.ktx");
        assert_eq!(fix_asset_path("assets/bashe.astc.ktx"), "assets/bashe.s3tc.ktx");
        assert_eq!(fix_asset_path("assets/bashe.high.astc.ktx"), "assets/bashe.s3tc.ktx");
        assert_eq!(fix_asset_path("assets/bashe.png"), "assets/bashe.png");
    }

}

