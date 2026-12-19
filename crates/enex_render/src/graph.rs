//! Мини-render graph: топосортировка проходов + планирование барьеров.
//!
//! Модель:
//!  - Ресурсы (изображения) создаются графом (transient) или приходят извне (external: swapchain/текстуры).
//!  - Каждый проход объявляет, что читает и что пишет.
//!  - compile() строит порядок и список транзишенов: когда ресурс меняет
//!    характер доступа (Write->Read, Read->Write, Write->Write) — нужен барьер.
//!    Read->Read барьера не требует (все только читают).

use bitflags::bitflags;

/// Нейтральный идентификатор ресурса — это индекс в graphs.images
pub type ResourceId = u32;
/// Нейтральный идентификатор прохода — индекс в graphs.passes
pub type PassId = u32;

bitflags! {
    /// Для чего используется изображение. Бэкенд переведёт в VkImageUsageFlags.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Usage: u32 {
        const COLOR_ATTACHMENT = 1 << 0;
        const DEPTH_ATTACHMENT = 1 << 1;
        const SAMPLED          = 1 << 2; // читается шейдером
        const TRANSFER_DST     = 1 << 3;
        const TRANSFER_SRC     = 1 << 4;
    }
}

/// Нейтральный формат пикселя (бэкенд замапит в VkFormat)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8Srgb,
    Rgba16Float,
    D32Float,
}

/// Описание изображения в графе
#[derive(Debug, Clone)]
pub struct ImageDesc {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub usage: Usage,
    pub mip_levels: u32,
    /// true — изображение принадлежит кому-то ещё (swapchain, загруженная текстура).
    /// Граф его НЕ создаёт и НЕ уничтожает, только планирует барьеры.
    pub external: bool,
}

/// Характер доступа к ресурсу в конкретном проходе.
/// Порядок «жёсткости»: запись сильнее чтения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ShaderRead,
    ColorAttachmentWrite,
    DepthAttachmentWrite,
    DepthAttachmentRead,
    TransferRead,
    TransferWrite,
    Present,
}

impl Access {
    /// Только чтение — два таких подряд не требуют барьера
    fn is_read(self) -> bool {
        matches!(
            self,
            Access::ShaderRead | Access::DepthAttachmentRead | Access::TransferRead
        )
    }
}

/// Одно использование ресурса: кто (pass) и как (access)
#[derive(Debug, Clone, Copy)]
pub struct Use {
    pub pass: PassId,
    pub access: Access,
}

/// Описание прохода
#[derive(Debug, Clone)]
pub struct PassDesc {
    pub name: String,
    pub reads: Vec<(ResourceId, Access)>,
    pub writes: Vec<(ResourceId, Access)>,
}

/// Запланированный переход ресурса между двумя проходами
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub resource: ResourceId,
    pub from: Access,
    pub to: Access,
    /// Между какими проходами вставить барьер (before = pass, который "to")
    pub before_pass: PassId,
}

/// Результат компиляции графа
#[derive(Debug, Clone)]
pub struct GraphPlan {
    pub order: Vec<PassId>,
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Default)]
pub struct RenderGraph {
    images: Vec<ImageDesc>,
    passes: Vec<PassDesc>,
}

impl RenderGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Добавить изображение, вернуть его id
    pub fn add_image(&mut self, desc: ImageDesc) -> ResourceId {
        let id = self.images.len() as ResourceId;
        self.images.push(desc);
        id
    }

    /// Добавить проход, вернуть его id
    pub fn add_pass(&mut self, desc: PassDesc) -> PassId {
        let id = self.passes.len() as PassId;
        self.passes.push(desc);
        id
    }

    pub fn image(&self, id: ResourceId) -> &ImageDesc {
        &self.images[id as usize]
    }

    /// Собрать план: порядок проходов + транзишены.
    /// Упрощение: порядок объявления проходов = порядок исполнения
    /// (зависимости всегда идут от более раннего writer к более позднему reader).
    pub fn compile(&self) -> GraphPlan {
        // 1. Собираем для каждого ресурса хронологический список использований
        let mut uses: Vec<Vec<Use>> = vec![Vec::new(); self.images.len()];
        for (pid, p) in self.passes.iter().enumerate() {
            for &(rid, acc) in &p.writes {
                uses[rid as usize].push(Use {
                    pass: pid as PassId,
                    access: acc,
                });
            }
            for &(rid, acc) in &p.reads {
                uses[rid as usize].push(Use {
                    pass: pid as PassId,
                    access: acc,
                });
            }
        }
        // Внутри одного прохода write и read одного ресурса — сортировка не нужна;
        // но между проходами упорядочиваем по pass id (объявление уже по порядку).
        for u in uses.iter_mut() {
            u.sort_by_key(|x| x.pass);
        }

        // 2. Валидация: каждый read обязан иметь writer раньше ИЛИ ресурс external
        for (rid, u) in uses.iter().enumerate() {
            for x in u {
                if x.access.is_read() && !self.images[rid].external {
                    let has_earlier_writer =
                        u.iter().any(|y| y.pass < x.pass && !y.access.is_read());
                    if !has_earlier_writer {
                        // Не страшно для плана, но логируем — граф потенциально неверный
                        enex_core::warn!(
                            "render_graph: ресурс '{}' читается в pass {} без более раннего writer",
                            self.images[rid].name,
                            x.pass
                        );
                    }
                }
            }
        }

        // 3. Транзишены: между соседними использованиями, если доступ меняется
        let mut transitions = Vec::new();
        for (rid, u) in uses.iter().enumerate() {
            for pair in u.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                // Read->Read одного типа — барьер не нужен
                if a.access.is_read() && b.access.is_read() && a.access == b.access {
                    continue;
                }
                // Тот же проход (write+read внутри одного) — барьер не нужен
                if a.pass == b.pass {
                    continue;
                }
                transitions.push(Transition {
                    resource: rid as ResourceId,
                    from: a.access,
                    to: b.access,
                    before_pass: b.pass,
                });
            }
        }

        GraphPlan {
            order: (0..self.passes.len() as PassId).collect(),
            transitions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(name: &str, external: bool) -> ImageDesc {
        ImageDesc {
            name: name.into(),
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8Srgb,
            usage: Usage::COLOR_ATTACHMENT,
            mip_levels: 1,
            external,
        }
    }

    #[test]
    fn write_then_read_emits_one_transition() {
        let mut g = RenderGraph::new();
        let a = g.add_image(img("gbuffer", false));
        let p0 = g.add_pass(PassDesc {
            name: "main".into(),
            reads: vec![],
            writes: vec![(a, Access::ColorAttachmentWrite)],
        });
        let p1 = g.add_pass(PassDesc {
            name: "post".into(),
            reads: vec![(a, Access::ShaderRead)],
            writes: vec![],
        });
        let plan = g.compile();
        assert_eq!(plan.order, vec![p0, p1]);
        assert_eq!(plan.transitions.len(), 1);
        assert_eq!(
            plan.transitions[0],
            Transition {
                resource: a,
                from: Access::ColorAttachmentWrite,
                to: Access::ShaderRead,
                before_pass: p1
            }
        );
    }

    #[test]
    fn two_reads_after_write_emit_only_one_transition() {
        let mut g = RenderGraph::new();
        let a = g.add_image(img("tex", false));
        g.add_pass(PassDesc {
            name: "w".into(),
            reads: vec![],
            writes: vec![(a, Access::TransferWrite)],
        });
        g.add_pass(PassDesc {
            name: "r1".into(),
            reads: vec![(a, Access::ShaderRead)],
            writes: vec![],
        });
        g.add_pass(PassDesc {
            name: "r2".into(),
            reads: vec![(a, Access::ShaderRead)],
            writes: vec![],
        });
        let plan = g.compile();
        // write->read (1 барьер), read->read (0) => ровно 1
        assert_eq!(plan.transitions.len(), 1);
    }

    #[test]
    fn write_write_emits_transition() {
        let mut g = RenderGraph::new();
        let a = g.add_image(img("swap", false));
        g.add_pass(PassDesc {
            name: "p".into(),
            reads: vec![],
            writes: vec![(a, Access::ColorAttachmentWrite)],
        });
        g.add_pass(PassDesc {
            name: "q".into(),
            reads: vec![],
            writes: vec![(a, Access::ColorAttachmentWrite)],
        });
        assert_eq!(g.compile().transitions.len(), 1);
    }

    #[test]
    fn external_input_read_needs_no_writer() {
        let mut g = RenderGraph::new();
        let tex = g.add_image(img("checker", true)); // external
        g.add_pass(PassDesc {
            name: "draw".into(),
            reads: vec![(tex, Access::ShaderRead)],
            writes: vec![],
        });
        let plan = g.compile();
        // нет соседних использований => нет транзишенов
        assert_eq!(plan.transitions.len(), 0);
    }
}
