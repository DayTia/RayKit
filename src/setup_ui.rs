//! Dedicated RayKit setup shell. All maintenance actions require an explicit click.
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32 as C, Context, FontId, Painter, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, ViewportCommand};
use std::{cmp::Ordering, path::PathBuf, sync::mpsc::{self, Receiver, TryRecvError}, time::Duration};

use super::setup::{VERSION, version_cmp};
const BRAND: &[u8] = include_bytes!("../assets/icons/brand.png");
const SETUP_ICON: &[u8] = include_bytes!("../assets/icons/setup.png");
const UNINSTALL_ICON: &[u8] = include_bytes!("../assets/icons/uninstall.png");
fn wizard_icon(uninstall: bool) -> &'static [u8] {
    if uninstall { UNINSTALL_ICON } else { SETUP_ICON }
}
const BG: C = C::from_rgb(25, 29, 33);
const FIELD: C = C::from_rgb(37, 43, 46);
const TEXT: C = C::from_rgb(240, 243, 240);
const DIM: C = C::from_rgb(174, 185, 183);
const MINT: C = C::from_rgb(149, 226, 198);
const DANGER: C = C::from_rgb(242, 159, 149);

#[derive(Clone, Copy, Eq, PartialEq)]
enum Page { Welcome, Location, Remove, Busy, Done, Failed }
#[derive(Clone, Copy, Eq, PartialEq)]
enum Task { Install, Update, Repair, Remove }
#[derive(Clone, Copy)]
enum Glyph { Arrow, Back, Folder, Layers, Frame, Check, Close, Min, Storage, Trash }
enum Msg { Progress(f32, &'static str), Finished(Result<Option<PathBuf>, String>) }

fn style(ctx: &Context, reduced: bool) {
    let mut fonts=egui::FontDefinitions::default();
    fonts.font_data.insert("rk-inter".into(), egui::FontData::from_static(include_bytes!("../assets/fonts/Inter.ttf")).into());
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0,"rk-inter".into());
    ctx.set_fonts(fonts);
    let mut s=(*ctx.style()).clone();
    s.visuals=egui::Visuals::dark();
    s.visuals.override_text_color=Some(TEXT);
    s.visuals.selection.bg_fill=C::from_rgb(61,100,89);
    s.visuals.window_fill=BG;
    s.visuals.extreme_bg_color=FIELD;
    s.visuals.widgets.inactive.bg_fill=FIELD;
    s.visuals.widgets.hovered.bg_fill=C::from_rgb(51,62,65);
    s.visuals.widgets.active.bg_fill=C::from_rgb(66,82,78);
    s.spacing.item_spacing=vec2(8.,7.);
    s.animation_time=if reduced {0.} else {0.18};
    ctx.set_style(s);
}

fn glyph(p: &Painter, g: Glyph, center: Pos2, size:f32, color:C) {
    let at=|x:f32,y:f32|center+vec2(x,y)*size;
    let pen=Stroke::new((size*0.1).clamp(1.1,2.2),color);
    let line=|coords:&[(f32,f32)]|{
        p.add(egui::Shape::line(coords.iter().map(|&(x,y)|at(x,y)).collect(),pen));
    };
    match g {
        Glyph::Arrow=>{line(&[(-0.36,0.),(0.34,0.)]);line(&[(0.04,-0.3),(0.34,0.),(0.04,0.3)]);}
        Glyph::Back=>{line(&[(0.33,0.),(-0.34,0.)]);line(&[(-0.04,-0.3),(-0.34,0.),(-0.04,0.3)]);}
        Glyph::Check=>line(&[(-0.36,0.),(-0.09,0.26),(0.38,-0.27)]),
        Glyph::Close=>{line(&[(-0.28,-0.28),(0.28,0.28)]);line(&[(-0.28,0.28),(0.28,-0.28)]);}
        Glyph::Min=>line(&[(-0.28,0.),(0.28,0.)]),
        Glyph::Folder=>line(&[(-0.43,0.29),(-0.43,-0.30),(-0.11,-0.30),(0.,-0.17),(0.43,-0.17),(0.43,0.29),(-0.43,0.29)]),
        Glyph::Layers=>{line(&[(-0.42,-0.15),(0.,-0.38),(0.42,-0.15),(0.,0.08),(-0.42,-0.15)]);line(&[(-0.39,0.06),(0.,0.28),(0.39,0.06)]);line(&[(-0.35,0.25),(0.,0.44),(0.35,0.25)]);}
        Glyph::Frame=>{let r=Rect::from_two_pos(at(-0.42,-0.30),at(0.42,0.30));p.rect_stroke(r,2,pen,egui::StrokeKind::Inside);line(&[(-0.24,0.15),(-0.06,-0.06),(0.04,0.03),(0.18,-0.10),(0.33,0.13)]);}
        Glyph::Storage=>{line(&[(-0.39,0.05),(-0.28,-0.30),(0.29,-0.30),(0.39,0.05),(0.39,0.29),(-0.39,0.29),(-0.39,0.05),(0.39,0.05)]);}
        Glyph::Trash=>{line(&[(-0.38,-0.22),(0.38,-0.22)]);line(&[(-0.23,-0.18),(-0.18,0.35),(0.18,0.35),(0.23,-0.18)]);line(&[(-0.12,-0.33),(0.12,-0.33)]);}
    }
}

enum Flavor{ Primary, Quiet, Danger }
fn button(ui:&mut Ui,text:&str,g:Glyph,flavor:Flavor, width:f32) -> egui::Response {
    let response=ui.add_sized(vec2(width,40.),egui::Button::new(RichText::new(text).color(C::TRANSPARENT)).frame(false));
    // Standard button provides keyboard navigation and the accessible label;
    // make its text transparent and paint our rounded face only once.
    let r=response.rect;
    let hovered=response.hovered()||response.has_focus();
    let (base,hi,fg)=match flavor{
        Flavor::Primary=>(MINT,C::from_rgb(173,241,211),C::from_rgb(20,42,34)),
        Flavor::Quiet=>(FIELD,C::from_rgb(50,59,60),TEXT),
        Flavor::Danger=>(C::from_rgb(82,51,49),C::from_rgb(106,62,57),C::from_rgb(255,216,208)),
    };
    let hover=ui.ctx().animate_bool_with_time(response.id.with("hot"),hovered,ui.style().animation_time);
    let c=egui::lerp(egui::Rgba::from(base)..=egui::Rgba::from(hi),hover);
    ui.painter().rect_filled(r,9,C::from(c));
    if response.has_focus(){ui.painter().rect_stroke(r.shrink(1.),8,Stroke::new(1.5,TEXT),egui::StrokeKind::Inside);}
    let galley=ui.painter().layout_no_wrap(text.to_owned(),FontId::proportional(14.),fg);
    let group=galley.size().x+25.;let left=r.center().x-group/2.;
    ui.painter().galley(pos2(left,r.center().y-galley.size().y/2.),galley,fg);
    glyph(ui.painter(),g,pos2(left+group-7.,r.center().y),17.,fg);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn information(ui:&mut Ui,g:Glyph,name:&str,desc:&str) {
    ui.horizontal(|ui|{
        let (r,_)=ui.allocate_exact_size(vec2(35.,35.),Sense::hover());
        ui.painter().rect_filled(r,9,FIELD);glyph(ui.painter(),g,r.center(),21.,MINT);
        ui.vertical(|ui|{
            ui.spacing_mut().item_spacing.y=2.;
            ui.label(RichText::new(name).size(13.7).color(TEXT));
            ui.label(RichText::new(desc).size(12.).color(DIM));
        });
    });
}

fn illustration(ui:&mut Ui,r:Rect,tex:&egui::TextureHandle,phase:f32,acrylic:bool){
    let p=ui.painter().with_clip_rect(r);
    let bg=|x:u8,y:u8,z:u8|C::from_rgb(x,y,z);
    p.rect_filled(r,0,if acrylic { C::from_rgba_unmultiplied(24, 33, 34, 39) } else { bg(24,33,34) });
    // A sheet of light crossing a physical lens. Drawn locally at display DPI,
    // no embedded web view, remote imagery, or animation surface allocation.
    let w=r.width(); let h=r.height();
    let a=|x:f32,y:f32|pos2(r.left()+x*w,r.top()+y*h);
    for j in 0..37{
        let k=j as f32/36.;
        let y=0.2+k*0.68;
        let c=(36.+30.*(1.-(2.*k-1.).abs())) as u8;
        p.add(egui::Shape::line(vec![a(-0.14,y+0.06),a(0.38,0.45+(k-0.5)*0.14),a(0.54,0.41+(k-0.5)*0.15),a(1.19,0.05+k*0.52)],Stroke::new(1.,bg(c-7,c+8,c+6))));
    }
    let ctr=a(0.53,0.42);
    let rr=w.min(330.)*0.245;
    for i in (0..6).rev() {
        let tilt:f32=-0.22;
        let off=vec2(-i as f32*1.9,i as f32*2.);
        let mut points=Vec::with_capacity(91);
        for k in 0..=90{let t=k as f32*std::f32::consts::TAU/90.;let x=rr*t.cos();let y=rr*0.83*t.sin();points.push(ctr+off+vec2(x*tilt.cos()-y*tilt.sin(),x*tilt.sin()+y*tilt.cos()));}
        p.add(egui::Shape::convex_polygon(points,if i==0{bg(33,49,48)}else{bg(22,32,34)},Stroke::new(if i==0{1.6}else{1.},if i==0 {bg(118,165,151)}else{bg(53,74,71)})));
    }
    let side=rr*1.25*(0.96+phase*0.04);
    p.image(tex.id(),Rect::from_center_size(ctr,Vec2::splat(side)),Rect::from_min_max(Pos2::ZERO,pos2(1.,1.)),C::WHITE);
    p.text(a(0.11,0.81),Align2::LEFT_CENTER,"RayKit",FontId::proportional(33.),TEXT);
    p.text(a(0.115,0.89),Align2::LEFT_CENTER,"Rendering toolkit",FontId::proportional(13.),DIM);
}

struct Setup {
    page:Page, task:Task, previous:Option<(PathBuf,String)>, path:PathBuf, desktop:bool,
    purge:bool, percent:f32, stage:String, error:String,
    channel:Option<Receiver<Msg>>, brand:egui::TextureHandle, chrome:egui::TextureHandle, uninstall:bool, changed:f64, dir:f32, reduced:bool, acrylic:bool,
}
impl Setup {
    fn new(ctx:&Context, uninstall:bool, acrylic:bool)->Self{
        let reduced=super::reduced_motion();style(ctx,reduced);
        let img=image::load_from_memory(BRAND).expect("packaged RayKit icon").into_rgba8();
        let tex=ctx.load_texture("raykit:setup:brand",egui::ColorImage::from_rgba_unmultiplied([img.width() as usize,img.height() as usize],img.as_raw()),egui::TextureOptions::LINEAR);
        let chrome_image=image::load_from_memory(wizard_icon(uninstall)).expect("wizard icon").into_rgba8();
        let chrome=ctx.load_texture("raykit:setup:chrome",egui::ColorImage::from_rgba_unmultiplied([chrome_image.width() as usize,chrome_image.height() as usize],chrome_image.as_raw()),egui::TextureOptions::LINEAR);
        let previous=super::installed();
        let path=previous.as_ref().map(|v|v.0.clone()).or_else(||super::default_install_dir().ok()).unwrap_or_default();
        let page=if uninstall && previous.is_some() {Page::Remove} else {Page::Welcome};
        Self{page,task:Task::Install,previous,path,desktop:false,purge:false,percent:0.,stage:String::new(),error:String::new(),channel:None,brand:tex,chrome,uninstall,changed:ctx.input(|i|i.time),dir:1.,reduced,acrylic}
    }
    fn change(&mut self,ctx:&Context,page:Page,direction:f32){self.page=page;self.dir=direction;self.changed=ctx.input(|i|i.time);ctx.request_repaint();}
    fn task_available(&self)->Option<Task>{match self.previous.as_ref().map(|v| version_cmp(&v.1)) {
        None=>Some(Task::Install),Some(Some(Ordering::Less))=>Some(Task::Update),Some(Some(Ordering::Equal))=>Some(Task::Repair),_=>None,
    }}
    fn run_task(&mut self,ctx:&Context,task:Task) {
        if self.channel.is_some(){return;}
        if task!=Task::Remove && (self.task_available()!=Some(task)||self.path.as_os_str().is_empty()){return;}
        if task==Task::Remove && (self.previous.is_none()||self.page!=Page::Remove){return;}
        self.task=task;self.percent=0.;self.stage="Preparing…".into();self.error.clear();
        let path=self.path.clone();let desk=self.desktop;let purge=self.purge;
        let (tx,rx)=mpsc::channel();self.channel=Some(rx);self.change(ctx,Page::Busy,1.);
        let wake=ctx.clone();
        let res=std::thread::Builder::new().name("raykit-maintenance".into()).spawn(move||{
            let cb=|v:f32,s:&'static str|{let _=tx.send(Msg::Progress(v,s));wake.request_repaint();};
            let res=if task==Task::Remove {super::uninstall(purge,cb).map(|_|None)} else {super::install(&path,desk,cb).map(Some)};
            let _=tx.send(Msg::Finished(res));wake.request_repaint();
        });
        if let Err(e)=res {self.channel=None;self.error=e.to_string();self.change(ctx,Page::Failed,1.);}
    }
    fn pump(&mut self,ctx:&Context){
        loop {
            let Some(rx)=self.channel.as_ref() else {return;};
            match rx.try_recv(){
                Ok(Msg::Progress(v,s))=>{if v.is_finite(){self.percent=self.percent.max(v.clamp(0.,1.));}self.stage=s.to_owned();}
                Ok(Msg::Finished(result))=>{self.channel=None;
                    match result {Ok(_)=>{self.percent=1.;self.change(ctx,Page::Done,1.);}
                    Err(msg)=>{self.error=msg;self.change(ctx,Page::Failed,1.);}}return;}
                Err(TryRecvError::Empty)=>return,
                Err(TryRecvError::Disconnected)=>{self.channel=None;self.error="The setup worker stopped. Check the installation folder before retrying.".into();self.change(ctx,Page::Failed,1.);return;}
            }
        }
    }
    fn draw(&mut self,ctx:&Context){
        self.pump(ctx);
        if self.page==Page::Busy && ctx.input(|i| i.viewport().close_requested()) {ctx.send_viewport_cmd(ViewportCommand::CancelClose);}
        let age=(ctx.input(|i| i.time)-self.changed).max(0.) as f32;
        let t=if self.reduced {1.} else {(age/0.32).clamp(0.,1.)}; let phase=1.-(1.-t).powi(3);
        if t<1.{ctx.request_repaint_after(Duration::from_millis(16));}
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(crate::window_material::graphite(BG, self.acrylic))).show(ctx,|ui|{
            let all=ui.max_rect();
            let title=Rect::from_min_max(all.min,pos2(all.right(),all.top()+43.));
            let chrome=ui.painter().clone();
            let drag=ui.interact(Rect::from_min_max(title.min,pos2(title.right()-85.,title.bottom())),ui.id().with("drag"),Sense::drag());
            if drag.drag_started(){ctx.send_viewport_cmd(ViewportCommand::StartDrag);}
            chrome.image(self.chrome.id(),Rect::from_center_size(pos2(title.left()+24.,title.center().y),vec2(24.,24.)),Rect::from_min_max(Pos2::ZERO,pos2(1.,1.)),C::WHITE);
            chrome.text(pos2(title.left()+45.,title.center().y),Align2::LEFT_CENTER,format!("RayKit {}  ·  {VERSION}", if self.uninstall {"Uninstall"} else {"Setup"}),FontId::proportional(12.5),DIM);
            for (n,g,hint) in [(0,Glyph::Close,"Close setup"),(1,Glyph::Min,"Minimize setup")]{
                let busy=n==0 && self.page==Page::Busy;
                let r=Rect::from_center_size(pos2(title.right()-22.-n as f32*37.,title.center().y),vec2(33.,29.));
                let mut child=ui.new_child(egui::UiBuilder::new().id_salt(("chrome",n)).max_rect(r));
                child.set_enabled(!busy);
                let resp=child.add_sized(r.size(),egui::Button::new("").frame(false));
                resp.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Button,!busy,hint));
                if resp.hovered()||resp.has_focus(){chrome.rect_filled(r,6,FIELD);}
                glyph(&chrome,g,r.center(),17.,if busy{C::from_gray(90)} else {DIM});
                if resp.on_hover_text(hint).clicked(){ctx.send_viewport_cmd(if n==0{ViewportCommand::Close}else{ViewportCommand::Minimized(true)});}
            }
            chrome.hline(all.x_range(),title.bottom(),Stroke::new(1.,C::from_rgb(49,55,58)));
            let body=Rect::from_min_max(pos2(all.left(),title.bottom()+1.),all.max);
            let art_w=if body.width()>=680. {(0.355*body.width()).clamp(220.,340.)}else{0.};
            if art_w>0. {illustration(ui,Rect::from_min_size(body.min,vec2(art_w,body.height())),&self.brand,phase,self.acrylic);}
            let margin=if body.width()<560.{20.}else{30.};
            let panel=Rect::from_min_max(pos2(body.left()+art_w+margin,body.top()+24.),pos2(body.right()-margin,body.bottom()-20.));
            if panel.width()<40.||panel.height()<90.{return;}
            let anim=vec2((1.-phase)*12.*self.dir,0.);
            let content=Rect::from_min_max(panel.min,pos2(panel.right(),panel.bottom()-60.));
            let moving=content.translate(anim);
            let mut inner=ui.new_child(egui::UiBuilder::new().id_salt(("body",self.page as u8)).max_rect(moving).layout(egui::Layout::top_down(Align::Min)));
            inner.set_clip_rect(content);inner.set_opacity(0.3+0.7*phase);
            egui::ScrollArea::vertical().auto_shrink([false,false]).show(&mut inner,|ui|{
                ui.set_width(ui.available_width());
                let mark=match self.page {
                    Page::Welcome if self.previous.is_some()=>"INSTALLATION MANAGER",Page::Welcome=>"RAYKIT  /  WINDOWS",
                    Page::Location=>"INSTALLATION OPTIONS",Page::Remove=>"UNINSTALL",Page::Busy=>"IN PROGRESS",
                    Page::Done=>"FINISHED",Page::Failed=>"SETUP NOTICE",
                };
                ui.label(RichText::new(mark).size(10.5).color(MINT).strong().extra_letter_spacing(1.4));
                ui.add_space(6.);
                let (heading,desc)=match self.page{
                    Page::Welcome=>match self.task_available(){
                        Some(Task::Install)=>("Install RayKit","Your V-Ray tools in one workspace."),
                        Some(Task::Update)=>("Update RayKit","A newer version of the toolkit is ready."),
                        Some(Task::Repair)=>("Manage RayKit","Restore program files or remove this installation."),
                        _=>("Manage RayKit","This installer cannot replace a newer or unrecognized version."),
                    },
                    Page::Location=>match self.task_available(){
                        Some(Task::Update)=>("Update options","The current installation will be updated in place."),
                        Some(Task::Repair)=>("Repair options","Restore this version without resetting your preferences."),
                        _=>("Install options","Choose where RayKit will live on this computer."),
                    },
                    Page::Remove=>("Remove RayKit?","Program files will be removed. Your render projects and V-Ray installation are not affected."),
                    Page::Busy=>match self.task{
                        Task::Remove=>("Removing RayKit","Keep setup open until removal is complete."),
                        Task::Repair=>("Repairing RayKit","Restoring the files in your installation."),
                        Task::Update=>("Updating RayKit","Replacing the application with the packaged release."),
                        Task::Install=>("Installing RayKit","Unpacking the toolkit into your chosen folder."),
                    },
                    Page::Done=>match self.task{
                        Task::Remove=>("RayKit removed","RayKit is no longer installed for this user."),
                        Task::Repair=>("Repair complete","RayKit was repaired successfully."),
                        Task::Update=>("RayKit updated","RayKit was updated successfully."),
                        Task::Install=>("RayKit is installed","Installation completed successfully."),
                    },
                    Page::Failed=>("Setup needs attention","Review the details below before trying again."),
                };
                if self.page == Page::Done {
                    ui.horizontal(|ui| {
                        let (icon, _) = ui.allocate_exact_size(vec2(40.,40.),Sense::hover());
                        ui.painter().rect_filled(icon,10,FIELD);
                        glyph(ui.painter(),Glyph::Check,icon.center(),21.,MINT);
                        ui.add_space(5.);
                        ui.label(RichText::new(heading).size(if panel.width()<365.{27.}else{32.}).color(TEXT));
                    });
                    ui.label(RichText::new(desc).size(14.).color(DIM));
                } else {
                    ui.label(RichText::new(heading).size(if panel.width()<328.{29.}else{34.}).color(TEXT));
                    ui.label(RichText::new(desc).size(14.).color(DIM));
                }
                ui.add_space(14.);
                match self.page{
                    Page::Welcome=>{
                        if let Some((_,ver))=&self.previous{
                            information(ui,Glyph::Layers,"Installed RayKit",ver);
                        }else{
                            information(ui,Glyph::Layers,"Render & monitor","Manage renders, jobs and servers.");
                            ui.add_space(5.);
                            information(ui,Glyph::Frame,"View & process","Inspect images, sequences and render passes.");
                        }
                    }
                    Page::Location=>{
                        ui.label(RichText::new("Application folder").size(13.5).color(TEXT));
                        let path=if self.path.as_os_str().is_empty() {"Choose a folder".to_owned()}else{self.path.display().to_string()};
                        let can_browse=self.previous.is_none();
                        let selected=egui::Frame::NONE.fill(FIELD).corner_radius(8).inner_margin(egui::Margin::symmetric(8,6)).show(ui,|ui|{
                            let width=ui.available_width();ui.set_width(width);
                            ui.horizontal(|ui|{
                                let (r,_)=ui.allocate_exact_size(vec2(18.,18.),Sense::hover());glyph(ui.painter(),Glyph::Folder,r.center(),18.,MINT);
                                if can_browse {
                                    let w=(ui.available_width()-73.).max(30.);
                                    ui.add_sized([w,23.],egui::Label::new(RichText::new(&path).size(12.5)).truncate()).on_hover_text(&path);
                                    ui.add_sized([58.,25.],egui::Button::new(RichText::new("Browse").size(12.)).corner_radius(6)).clicked()
                                }else{
                                    ui.add(egui::Label::new(RichText::new(&path).size(12.5)).truncate()).on_hover_text(&path);false
                                }
                            }).inner
                        }).inner;
                        if selected{
                            let mut dlg=rfd::FileDialog::new().set_title("Choose RayKit installation folder");
                            if self.path.is_dir(){dlg=dlg.set_directory(&self.path);}
                            if let Some(p)=dlg.pick_folder(){self.path=p;}
                        }
                        ui.add_space(7.);
                        if self.previous.is_none(){ui.checkbox(&mut self.desktop,RichText::new("Create a desktop shortcut").size(13.).color(TEXT));}
                        else{ui.checkbox(&mut self.desktop,RichText::new("Add a desktop shortcut").size(13.).color(TEXT));}
                    }
                    Page::Remove=>{
                        if let Some((p,_))=&self.previous{ui.add(egui::Label::new(RichText::new(p.display().to_string()).size(12.).color(DIM)).truncate()).on_hover_text(p.display().to_string());}
                        ui.add_space(6.);ui.checkbox(&mut self.purge,RichText::new("Also remove RayKit settings").size(14.).color(TEXT));
                        ui.label(RichText::new(if self.purge {"RayKit preferences will be permanently deleted."}else{"Your settings will be kept."}).size(12.).color(if self.purge{DANGER}else{DIM}));
                    }
                    Page::Busy=>{
                        let desired=self.percent;let display=if self.reduced{desired}else{ctx.animate_value_with_time(egui::Id::new("setup-progress"),desired,0.16)};
                        ui.horizontal(|ui|{ui.label(RichText::new(&self.stage).size(13.));ui.with_layout(egui::Layout::right_to_left(Align::Center),|ui|{ui.label(RichText::new(format!("{}%",(desired*100.).round() as u32)).size(13.).color(MINT));});});
                        let (track,_)=ui.allocate_exact_size(vec2(ui.available_width(),8.),Sense::hover());
                        ui.painter().rect_filled(track,4,FIELD);
                        if display>0.{let fill=Rect::from_min_size(track.min,vec2((track.width()*display).min(track.width()),8.));ui.painter().rect_filled(fill,4,MINT);}
                        ctx.request_repaint_after(Duration::from_millis(180));
                    }
                    Page::Done=>{
                        if self.task == Task::Remove { information(ui,Glyph::Check,"Removal complete",if self.purge{"RayKit settings were removed."}else{"Your RayKit settings were kept."}); }
                    }
                    Page::Failed=>{ui.add(egui::Label::new(RichText::new(&self.error).size(13.).color(DANGER)).wrap());}
                }
            });
            let bottom=Rect::from_min_max(pos2(panel.left(),panel.bottom()-43.),panel.max);
            let mut foot=ui.new_child(egui::UiBuilder::new().id_salt(("actions",self.page as u8)).max_rect(bottom).layout(egui::Layout::right_to_left(Align::Center)));
            match self.page{
                Page::Welcome=>{
                    if let Some(task)=self.task_available(){
                        let s=match task{Task::Update=>"Update",Task::Repair=>"Repair",_=>"Continue"};
                        if button(&mut foot,s,Glyph::Arrow,Flavor::Primary,115.).clicked(){self.change(ctx,Page::Location,1.);}
                    }
                    if self.previous.is_some() && button(&mut foot,"Uninstall",Glyph::Trash,Flavor::Quiet,103.).clicked(){self.purge=false;self.change(ctx,Page::Remove,1.);}
                }
                Page::Location=>{
                    let task=self.task_available().unwrap_or(Task::Install);
                    let text=match task{Task::Update=>"Update RayKit",Task::Repair=>"Repair RayKit",_=>"Install RayKit"};
                    let can=!self.path.as_os_str().is_empty();
                    if foot.add_enabled_ui(can,|ui|button(ui,text,Glyph::Arrow,Flavor::Primary,141.)).inner.clicked(){self.run_task(ctx,task);}
                    if button(&mut foot,"Back",Glyph::Back,Flavor::Quiet,84.).clicked(){self.change(ctx,Page::Welcome,-1.);}
                }
                Page::Remove=>{
                    if button(&mut foot,"Uninstall",Glyph::Trash,Flavor::Danger,122.).clicked(){self.run_task(ctx,Task::Remove);}
                    if button(&mut foot,"Keep RayKit",Glyph::Back,Flavor::Quiet,123.).clicked(){self.purge=false;self.change(ctx,Page::Welcome,-1.);}
                }
                Page::Busy=>{foot.label(RichText::new("Setup is working…").size(12.5).color(DIM));}
                Page::Done=>{
                    if button(&mut foot,"Close",Glyph::Check,Flavor::Primary,112.).clicked(){
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                Page::Failed=>{
                    if button(&mut foot,"Go back",Glyph::Back,Flavor::Primary,115.).clicked(){
                        self.previous=super::installed();if let Some((p,_))=&self.previous {self.path=p.clone();}
                        self.error.clear();self.purge=false;self.change(ctx,Page::Welcome,-1.);
                    }
                }
            }
        });
    }
}
impl eframe::App for Setup{
    fn update(&mut self,ctx:&Context,_:&mut eframe::Frame){self.draw(ctx);}
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] { [0., 0., 0., 0.] }
}
// Opt-in renderer evidence used in disposable Windows CI. Captures only
// this wizard's egui frame, never the desktop or another window.
struct CaptureFrame {
    wizard: Setup,
    output: PathBuf,
    started: std::time::Instant,
    requested: bool,
    result: std::rc::Rc<std::cell::RefCell<Option<Result<(), String>>>>,
}
impl eframe::App for CaptureFrame {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] { [0., 0., 0., 0.] }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.wizard.draw(ctx);
        let frame = ctx.input(|i| i.events.iter().find_map(|event| {
            if let egui::Event::Screenshot { image, .. } = event { Some(image.clone()) } else { None }
        }));
        if let Some(frame) = frame {
            let [width, height] = frame.size;
            let result = if width < 520 || height < 385 || width > 2400 || height > 1600 {
                Err(format!("Unexpected wizard frame dimensions: {width}x{height}"))
            } else {
                let mut colors = std::collections::HashSet::new();
                let rgba: Vec<u8> = frame.pixels.iter().flat_map(|p| {
                    let c = p.to_srgba_unmultiplied();
                    colors.insert(c);
                    c
                }).collect();
                if colors.len() < 30 {
                    Err("Wizard frame was blank".to_owned())
                } else {
                    image::save_buffer_with_format(&self.output, &rgba, width as u32,
                        height as u32, image::ColorType::Rgba8, image::ImageFormat::Png)
                        .map_err(|e| e.to_string())
                }
            };
            *self.result.borrow_mut() = Some(result);
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if self.started.elapsed() > Duration::from_secs(12) {
            *self.result.borrow_mut() = Some(Err("Renderer did not return a wizard frame".to_owned()));
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            if !self.requested && self.started.elapsed() >= Duration::from_millis(600) {
                self.requested = true;
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
fn launch_with(uninstall: bool, renderer: eframe::Renderer, initialized: &std::cell::Cell<bool>) -> eframe::Result<()> {
    let (output, capture_done) = match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [flag, path] if flag == "--capture-setup-frame" => (Some(PathBuf::from(path)), false),
        [flag, path] if flag == "--capture-setup-done" => (Some(PathBuf::from(path)), true),
        _ => (None, false),
    };
    let capture = output.is_some();
    let result = std::rc::Rc::new(std::cell::RefCell::new(None));
    let app_result = result.clone();
    let image = image::load_from_memory(wizard_icon(uninstall)).expect("packaged wizard icon").into_rgba8();
    let icon = egui::IconData { width: image.width(), height: image.height(), rgba: image.into_raw() };
    let mut wgpu = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu.wgpu_setup {
        setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12 | eframe::wgpu::Backends::VULKAN;
        setup.power_preference = eframe::wgpu::PowerPreference::LowPower;
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(if uninstall {"RayKit Uninstall"} else {"RayKit Setup"}).with_decorations(false)
            .with_icon(icon).with_transparent(crate::window_material::enabled()).with_inner_size([800.,440.]).with_min_inner_size([520.,385.]).with_resizable(false),
        renderer, centered: true, wgpu_options: wgpu, ..Default::default()
    };
    eframe::run_native("RayKit Setup", opts, Box::new(move |cc| {
        initialized.set(true);
        let acrylic = crate::window_material::install(cc);
        let mut wizard = Setup::new(&cc.egui_ctx, uninstall, acrylic);
        if capture_done {
            if wizard.previous.is_none() {
                return Err(std::io::Error::other("Completion capture requires an installed RayKit.").into());
            }
            wizard.change(&cc.egui_ctx, Page::Done, 1.);
        }
        if let Some(output) = output {
            Ok(Box::new(CaptureFrame { wizard, output, started: std::time::Instant::now(),
                requested: false, result: app_result }))
        } else {
            Ok(Box::new(wizard))
        }
    }))?;
    if capture {
        let captured = result.borrow_mut().take()
            .unwrap_or_else(|| Err("Wizard closed before rendering".to_owned()));
        if let Err(error) = captured {
            return Err(eframe::Error::AppCreation(std::io::Error::other(error).into()));
        }
    }
    Ok(())
}
fn launch(uninstall: bool) -> eframe::Result<()> {
    let initialized = std::cell::Cell::new(false);
    let result = launch_with(uninstall, eframe::Renderer::Wgpu, &initialized);
    if matches!(result, Err(eframe::Error::Wgpu(_))) && !initialized.get() {
        eprintln!("Setup graphics initialization failed on WGPU: {result:?}; trying OpenGL.");
        return launch_with(uninstall, eframe::Renderer::Glow, &initialized);
    }
    result
}
pub fn run() -> eframe::Result<()> { launch(false) }
pub fn run_uninstall() -> eframe::Result<()> { launch(true) }
