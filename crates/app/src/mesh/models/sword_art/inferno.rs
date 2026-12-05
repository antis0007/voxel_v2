//! Reference-shaped Inferno: ember blade, scrollwork hilt and curling fire.
use super::*;

const WIDTH: usize = 48;
const HEIGHT: usize = 128;
const FRAMES: usize = 12;
static FLAMES: LazyLock<Vec<Vec<Vertex3>>> = LazyLock::new(||
    (0..FRAMES).map(|frame| mesh(&flames(frame))).collect());

pub(super) fn mesh(grid: &[Option<Cell>]) -> Vec<Vertex3> {
    // Twice the painting resolution, retaining the existing physical grip and reach.
    extrude_grid(grid, WIDTH, HEIGHT, PIX * 0.5, GRIP_ROW * 2.0)
}
pub(super) fn draw_flames(m: &mut Model, frame: Mat4, time: f32) {
    append(m, frame, &FLAMES[(time.max(0.0) * 12.0) as usize % FRAMES]);
}
fn put(grid: &mut [Option<Cell>], x: i32, y: i32, rgb: [u8; 3], finish: f32, depth: f32) {
    if x >= 0 && x < WIDTH as i32 && y >= 0 && y < HEIGHT as i32 {
        grid[y as usize * WIDTH + x as usize] = Some(Cell { rgb, finish, depth });
    }
}
fn stroke(grid: &mut [Option<Cell>], points: &[(i32,i32)], radius: i32, rgb: [u8;3], finish: f32, depth: f32) {
    for pair in points.windows(2) {
        let ((ax,ay),(bx,by))=(pair[0],pair[1]);
        let steps=(bx-ax).abs().max((by-ay).abs()).max(1);
        for step in 0..=steps {
            let x=ax+(bx-ax)*step/steps; let y=ay+(by-ay)*step/steps;
            for dy in -radius..=radius { for dx in -radius..=radius {
                if dx*dx+dy*dy <= radius*radius+radius/2 { put(grid,x+dx,y+dy,rgb,finish,depth); }
            } }
        }
    }
}
// Deliberate, gently flamberged outline with one sharp point, not parallel rails.
fn bounds(y: i32) -> (i32,i32) {
    let centre=if y<28 { 26 } else if y<48 { 25 } else { 24 };
    let half=match y { 0..=7=>0,8..=17=>(y-6)/3,18..=29=>4,
        30..=43=>6,44..=57=>7,58..=69=>6,70..=79=>7,_=>5 };
    (centre-half,centre+half)
}
pub(super) fn body() -> Vec<Option<Cell>> {
    let mut g=vec![None;WIDTH*HEIGHT];
    for y in 7..92 {
        let (left,right)=bounds(y);
        for x in left..=right {
            let edge=(x-left).min(right-x);
            let ridge=x==24+(92-y)/22;
            let rgb=if edge==0 {[242,153,38]} else if edge==1 {[154,64,18]}
                else if ridge {[167,72,27]} else if x<24 {[100,37,16]} else {[61,23,13]};
            put(&mut g,x,y,rgb,METAL,if edge<2 {0.002} else {0.005});
        }
    }
    // Branched molten seams are embedded in the dark blade, as in the reference.
    for path in [&[(22,86),(20,73),(22,61),(21,48)][..],
                 &[(25,76),(29,66),(28,55),(30,43)][..],
                 &[(25,48),(24,34),(27,23)][..]] {
        stroke(&mut g,path,1,[187,72,13],METAL,0.0055);
        stroke(&mut g,path,0,[255,181,42],1.12,0.006);
    }
    // Leather grip and alternating diagonal wraps, seated behind the gold collar.
    for y in 98..117 { for x in 20..28 {
        let band=(y+x/2)%5;
        let rgb=if x==20||x==27 {[63,38,21]} else if band<2 {[159,111,63]} else {[101,65,35]};
        put(&mut g,x,y,rgb,DULL,if x==20||x==27 {0.007} else {0.011});
    } }
    // Opposing open scrolls, with dark bronze outlines and raised gold highlights.
    let scrolls=[&[(24,95),(17,91),(12,90),(8,92),(5,90),(4,84),(7,80),(10,81)][..],
        &[(24,95),(31,94),(36,96),(40,101),(40,106),(36,108),(33,105),(35,102)][..]];
    for path in scrolls {
        stroke(&mut g,path,3,[91,56,16],METAL,0.010);
        stroke(&mut g,path,2,[198,142,37],METAL,0.014);
        let highlight:Vec<_>=path.iter().map(|&(x,y)|(x-1,y-1)).collect();
        stroke(&mut g,&highlight,0,[255,229,116],METAL,0.015);
    }
    // Diamond guard boss with a raised amber centre.
    for y in 87i32..103 { for x in 16i32..32 {
        let d=(x-24).abs()+(y-95).abs(); if d>8 {continue;}
        let rgb=if d>=7 {[105,68,18]} else if d>=5 {[244,195,65]}
            else if x<24&&y<96 {[255,231,118]} else if d<3 {[190,120,24]} else {[120,75,20]};
        put(&mut g,x,y,rgb,METAL,0.017+(8-d) as f32*0.0005);
    } }
    // Rounded gold pommel, matching the reference's compact, jewelled cap.
    for y in 116i32..125 { for x in 18i32..30 {
        let d=(x-24).abs()+(y-120).abs(); if d>6 {continue;}
        let rgb=if d>=5 {[100,65,18]} else if x<24 {[247,201,67]} else {[169,112,25]};
        put(&mut g,x,y,rgb,METAL,0.012);
    } }
    stroke(&mut g,&[(23,117),(23,122)],0,[255,233,132],METAL,0.015);
    stroke(&mut g,&[(21,119),(26,119)],0,[255,233,132],METAL,0.015);
    g
}
fn flames(frame: usize) -> Vec<Option<Cell>> {
    let solid=body(); let mut g=vec![None;WIDTH*HEIGHT];
    // Broad hot roots follow the irregular blade rather than a rectangular border.
    for y in 7..90 {
        let (l,r)=bounds(y);
        for (x,side) in [(l-1,-1),(r+1,1)] {
            put(&mut g,x+side*2,y,[218,65,7],1.12,0.003);
            put(&mut g,x+side,y,[255,145,16],1.12,0.004);
            put(&mut g,x,y,[255,231,102],1.12,0.005);
        }
    }
    // Unequal sweeping tongues with open curls; their tips breathe independently.
    let paths:[&[(i32,i32)];7]=[
        &[(18,85),(12,79),(9,70),(5,65),(3,68),(4,73)],
        &[(18,68),(12,60),(10,51),(5,46),(3,48),(3,53)],
        &[(21,45),(15,37),(12,28),(14,21),(18,19),(20,22)],
        &[(30,85),(36,78),(42,78),(45,83),(44,89),(41,91)],
        &[(31,65),(38,59),(42,50),(40,43),(36,43)],
        &[(31,42),(36,32),(34,24),(31,19),(34,11),(37,8)],
        &[(26,17),(28,10),(27,5),(30,1)],
    ];
    for (n,path) in paths.iter().enumerate() {
        let wave=[0,0,1,1,2,1,0,-1,-1,-2,-1,0][(frame+n*2)%FRAMES];
        let points:Vec<_>=path.iter().enumerate().map(|(i,&(x,y))| {
            let bend=if i<2 {0} else {wave}; (x+bend,y+if i+1==path.len(){wave}else{0})
        }).collect();
        stroke(&mut g,&points,2,[191,48,5],1.12,0.003);
        stroke(&mut g,&points,1,[255,130,10],1.12,0.004);
        stroke(&mut g,&points[..points.len()-1],0,[255,224,82],1.12,0.005);
        stroke(&mut g,&points[..2],1,[255,241,148],1.12,0.006);
    }
    // No flame sheets through the hilt or blade; molten seams belong to the body.
    for (cell,body) in g.iter_mut().zip(solid) { if body.is_some(){*cell=None;} }
    g
}
pub(super) fn icon_grid() -> Vec<Option<Cell>> {
    let mut grid=body();for (cell,flame) in grid.iter_mut().zip(flames(3)) {
        if cell.is_none(){*cell=flame;}
    }grid
}
pub(super) fn icon() -> ([usize;2],Vec<u8>) {
    let grid=icon_grid();let mut rgba=Vec::with_capacity(WIDTH*HEIGHT*4);
    for cell in grid {rgba.extend_from_slice(&cell.map_or([0,0,0,0],|c|[c.rgb[0],c.rgb[1],c.rgb[2],255]));}
    ([WIDTH,HEIGHT],rgba)
}
