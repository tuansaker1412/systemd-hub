//! GTK widgets and pages. No direct D-Bus access.

mod about;
mod dashboard;
mod dependency_graph;
mod log_viewer;
mod service_detail;
mod service_list;
mod services;
mod settings;
mod sidebar;
mod unit_file_page;
mod unit_object;

pub use about::AboutPage;
pub use dashboard::DashboardPage;
pub use dependency_graph::DependencyGraph;
pub use log_viewer::LogViewer;
pub use service_detail::ServiceDetailPage;
pub use service_list::ServiceListPage;
pub use services::{InspectorPage, ServicesView};
pub use settings::SettingsPage;
pub use sidebar::{Sidebar, SidebarPage};
pub use unit_file_page::UnitFilePage;
pub use unit_object::UnitObject;
