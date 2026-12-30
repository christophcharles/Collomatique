//! Shared colloscope verification engine, status button widget, and detail dialog.
//!
//! [`VerificationController`] owns the background [`ColloscopeEvaluator`] cache and
//! the single non-modal [`blame_dialog::Dialog`] at the editor level so that both
//! the colloscope panel and the group-lists panel display the exact same status
//! button ([`VerificationButton`]), stay synchronized on every edit, and open the
//! exact same verification window.

mod blame_dialog;

use std::sync::Arc;

use gtk::prelude::{BoxExt, ButtonExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_constraints_colloscopes::{
    ColloscopeEvalScratch, ColloscopeEvaluator, SeverityLevel,
};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;

/// Summary of the current colloscope verification state rendered by [`VerificationButton`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationStatus {
    Computing,
    Valid,
    Warnings {
        count: usize,
        worst_severity: SeverityLevel,
    },
}

impl VerificationStatus {
    pub fn from_warnings(warnings: Option<&[(SeverityLevel, String)]>) -> Self {
        match warnings {
            None => Self::Computing,
            Some([]) => Self::Valid,
            Some(list) => Self::Warnings {
                count: list.len(),
                worst_severity: list[0].0,
            },
        }
    }
}

/// Whether the document has at least one week and one subject with interrogations.
pub fn has_colloscope_grid(params: &Parameters) -> bool {
    !params.periods.is_empty()
        && params.count_weeks() > 0
        && params
            .subjects
            .ordered_subject_list
            .iter()
            .any(|(_, s)| s.parameters.interrogation_parameters.is_some())
}

/// Whether the document has any colloscope grid or group lists worth verifying
/// (used to gate the verification status button on an otherwise empty document).
pub fn has_verifiable_content(params: &Parameters) -> bool {
    has_colloscope_grid(params) || !params.group_lists.group_list_map.is_empty()
}

fn warning_text(count: usize) -> String {
    match count {
        1 => "1 problème".into(),
        n => format!("{n} problèmes"),
    }
}

fn warning_icon_name(severity: SeverityLevel) -> &'static str {
    match severity {
        SeverityLevel::Infeasibility => "computer-fail-symbolic",
        SeverityLevel::Structural | SeverityLevel::Quality => "dialog-error-symbolic",
        SeverityLevel::Progressive => "dialog-warning-symbolic",
        SeverityLevel::Preference => "dialog-information-symbolic",
    }
}

fn warning_css_class(severity: SeverityLevel) -> &'static str {
    match severity {
        SeverityLevel::Infeasibility | SeverityLevel::Structural | SeverityLevel::Quality => {
            "error"
        }
        SeverityLevel::Progressive | SeverityLevel::Preference => "warning",
    }
}

/// Reusable header button displaying the live colloscope verification status
/// ("Vérification en cours…", "Colloscope valide", or "N problème(s)").
#[derive(Debug, Clone)]
pub struct VerificationButton {
    button: gtk::Button,
    computing_box: gtk::Box,
    valid_box: gtk::Box,
    warnings_box: gtk::Box,
    warning_icon: gtk::Image,
    warning_label: gtk::Label,
}

impl VerificationButton {
    pub fn new(on_clicked: impl Fn() + 'static) -> Self {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some("Afficher le détail de la vérification du colloscope"));
        button.connect_clicked(move |_| on_clicked());

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.set_valign(gtk::Align::Center);

        let computing_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        computing_box.set_valign(gtk::Align::Center);
        let spinner = adw::Spinner::new();
        spinner.set_valign(gtk::Align::Center);
        let computing_label = gtk::Label::new(Some("Vérification en cours…"));
        computing_label.add_css_class("caption");
        computing_label.add_css_class("dimmed");
        computing_box.append(&spinner);
        computing_box.append(&computing_label);

        let valid_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        valid_box.set_valign(gtk::Align::Center);
        valid_box.add_css_class("success");
        let valid_icon = gtk::Image::from_icon_name("object-select-symbolic");
        let valid_label = gtk::Label::new(Some("Colloscope valide"));
        valid_label.add_css_class("caption");
        valid_label.add_css_class("heading");
        valid_box.append(&valid_icon);
        valid_box.append(&valid_label);

        let warnings_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        warnings_box.set_valign(gtk::Align::Center);
        let warning_icon = gtk::Image::new();
        let warning_label = gtk::Label::new(None);
        warning_label.add_css_class("caption");
        warning_label.add_css_class("heading");
        warning_label.add_css_class("numeric");
        warning_label.set_use_markup(false);
        warnings_box.append(&warning_icon);
        warnings_box.append(&warning_label);

        content.append(&computing_box);
        content.append(&valid_box);
        content.append(&warnings_box);
        button.set_child(Some(&content));

        let widget = Self {
            button,
            computing_box,
            valid_box,
            warnings_box,
            warning_icon,
            warning_label,
        };
        widget.set_status(VerificationStatus::Computing);
        widget
    }

    pub fn widget(&self) -> &gtk::Button {
        &self.button
    }

    pub fn set_status(&self, status: VerificationStatus) {
        match status {
            VerificationStatus::Computing => {
                self.computing_box.set_visible(true);
                self.valid_box.set_visible(false);
                self.warnings_box.set_visible(false);
            }
            VerificationStatus::Valid => {
                self.computing_box.set_visible(false);
                self.valid_box.set_visible(true);
                self.warnings_box.set_visible(false);
            }
            VerificationStatus::Warnings {
                count,
                worst_severity,
            } => {
                self.computing_box.set_visible(false);
                self.valid_box.set_visible(false);
                self.warnings_box.remove_css_class("error");
                self.warnings_box.remove_css_class("warning");
                self.warnings_box
                    .add_css_class(warning_css_class(worst_severity));
                self.warning_icon
                    .set_icon_name(Some(warning_icon_name(worst_severity)));
                self.warning_label.set_label(&warning_text(count));
                self.warnings_box.set_visible(true);
            }
        }
    }
}

/// Compiled programmatic evaluator and reusable scratch buffers for a snapshot
/// of [`Parameters`].
struct EvaluatorCache {
    params: Parameters,
    evaluator: Arc<ColloscopeEvaluator>,
    scratch: ColloscopeEvalScratch,
}

#[derive(Debug)]
pub enum VerificationInput {
    Update(Box<Parameters>, Box<Colloscope>),
    ShowBlamedConstraints,
    PresentParent,
}

#[derive(Debug)]
pub enum VerificationOutput {
    StatusChanged(VerificationStatus),
    PresentParent,
}

#[derive(Debug)]
pub enum VerificationCommandOutput {
    EvaluatorBuilt {
        generation: u64,
        params: Parameters,
        evaluator: Arc<ColloscopeEvaluator>,
    },
}

/// Headless editor-level component owning the background IR evaluator and the
/// single [`blame_dialog::Dialog`].
pub struct VerificationController {
    params: Parameters,
    colloscope: Colloscope,
    initialized: bool,
    evaluator_cache: Option<EvaluatorCache>,
    evaluator_generation: u64,
    evaluator_build_in_flight: bool,
    warnings: Option<Vec<(SeverityLevel, String)>>,
    blame_dialog: Controller<blame_dialog::Dialog>,
}

#[relm4::component(pub)]
impl Component for VerificationController {
    type Init = gtk::Widget;
    type Input = VerificationInput;
    type Output = VerificationOutput;
    type CommandOutput = VerificationCommandOutput;

    view! {
        // Never attached to anything: this component exists for the evaluator
        // and its shared verification window alone.
        #[root]
        gtk::Box {
            set_visible: false,
        }
    }

    fn init(
        parent: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let blame_dialog = blame_dialog::Dialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                blame_dialog::DialogOutput::PresentParent => VerificationInput::PresentParent,
            });

        let model = Self {
            params: Parameters::default(),
            colloscope: Colloscope::default(),
            initialized: false,
            evaluator_cache: None,
            evaluator_generation: 0,
            evaluator_build_in_flight: false,
            warnings: None,
            blame_dialog,
        };

        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            VerificationInput::Update(params, colloscope) => {
                let params = *params;
                let colloscope = *colloscope;
                let params_changed = !self.initialized || params != self.params;
                let colloscope_changed = !self.initialized || colloscope != self.colloscope;

                self.initialized = true;
                self.params = params;
                self.colloscope = colloscope;

                if params_changed {
                    self.evaluator_generation += 1;
                    if self
                        .evaluator_cache
                        .as_ref()
                        .is_some_and(|cache| cache.params == self.params)
                    {
                        self.evaluate_current_colloscope();
                    } else {
                        self.warnings = None;
                        if !self.evaluator_build_in_flight {
                            self.launch_evaluator_build(sender.clone());
                        }
                    }
                    self.notify_observers(&sender);
                } else if colloscope_changed
                    && self
                        .evaluator_cache
                        .as_ref()
                        .is_some_and(|cache| cache.params == self.params)
                {
                    self.evaluate_current_colloscope();
                    self.notify_observers(&sender);
                }
            }
            VerificationInput::ShowBlamedConstraints => {
                self.blame_dialog
                    .sender()
                    .send(blame_dialog::DialogInput::Show)
                    .unwrap();
            }
            VerificationInput::PresentParent => {
                sender.output(VerificationOutput::PresentParent).unwrap();
            }
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            VerificationCommandOutput::EvaluatorBuilt {
                generation,
                params,
                evaluator,
            } => {
                self.evaluator_build_in_flight = false;
                if generation == self.evaluator_generation || params == self.params {
                    let scratch = evaluator.new_scratch();
                    self.evaluator_cache = Some(EvaluatorCache {
                        params,
                        evaluator,
                        scratch,
                    });
                    self.evaluate_current_colloscope();
                    self.notify_observers(&sender);
                } else if self.warnings.is_none() && self.initialized {
                    self.launch_evaluator_build(sender);
                }
            }
        }
    }
}

impl VerificationController {
    /// Compile the programmatic IR evaluator off the UI thread for the current
    /// parameters. At most one build runs at a time.
    fn launch_evaluator_build(&mut self, sender: ComponentSender<Self>) {
        assert!(!self.evaluator_build_in_flight);
        self.evaluator_build_in_flight = true;

        let generation = self.evaluator_generation;
        let params = self.params.clone();

        sender.spawn_oneshot_command(move || {
            let evaluator = Arc::new(ColloscopeEvaluator::new(&params));
            VerificationCommandOutput::EvaluatorBuilt {
                generation,
                params,
                evaluator,
            }
        });
    }

    /// Evaluate the current colloscope synchronously against the cached IR
    /// evaluator and store the sorted warnings.
    fn evaluate_current_colloscope(&mut self) {
        let Some(cache) = &mut self.evaluator_cache else {
            return;
        };
        let blame = cache
            .evaluator
            .check_with_scratch(&self.colloscope, &mut cache.scratch);
        let mut warnings: Vec<_> = blame
            .iter()
            .map(|desc| (desc.severity_level(), desc.user_readable(&self.params)))
            .collect();
        warnings.sort();
        self.warnings = Some(warnings);
    }

    /// Push the current verification state to the blame dialog and all status buttons.
    fn notify_observers(&self, sender: &ComponentSender<Self>) {
        let state = match &self.warnings {
            Some(warnings) => blame_dialog::ComputationState::Ready(warnings.clone()),
            None => blame_dialog::ComputationState::Computing,
        };
        self.blame_dialog
            .sender()
            .send(blame_dialog::DialogInput::Update(state))
            .unwrap();
        let status = VerificationStatus::from_warnings(self.warnings.as_deref());
        sender
            .output(VerificationOutput::StatusChanged(status))
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_from_warnings_tracks_computing_valid_and_worst_severity() {
        assert_eq!(
            VerificationStatus::from_warnings(None),
            VerificationStatus::Computing
        );
        assert_eq!(
            VerificationStatus::from_warnings(Some(&[])),
            VerificationStatus::Valid
        );
        let warnings = vec![
            (SeverityLevel::Structural, "first".to_string()),
            (SeverityLevel::Preference, "second".to_string()),
        ];
        assert_eq!(
            VerificationStatus::from_warnings(Some(&warnings)),
            VerificationStatus::Warnings {
                count: 2,
                worst_severity: SeverityLevel::Structural,
            }
        );
    }

    #[test]
    fn warning_formatting_matches_severity_and_count() {
        assert_eq!(warning_text(1), "1 problème");
        assert_eq!(warning_text(3), "3 problèmes");
        assert_eq!(
            warning_icon_name(SeverityLevel::Infeasibility),
            "computer-fail-symbolic"
        );
        assert_eq!(
            warning_icon_name(SeverityLevel::Structural),
            "dialog-error-symbolic"
        );
        assert_eq!(
            warning_icon_name(SeverityLevel::Quality),
            "dialog-error-symbolic"
        );
        assert_eq!(
            warning_icon_name(SeverityLevel::Progressive),
            "dialog-warning-symbolic"
        );
        assert_eq!(
            warning_icon_name(SeverityLevel::Preference),
            "dialog-information-symbolic"
        );
        assert_eq!(warning_css_class(SeverityLevel::Infeasibility), "error");
        assert_eq!(warning_css_class(SeverityLevel::Structural), "error");
        assert_eq!(warning_css_class(SeverityLevel::Quality), "error");
        assert_eq!(warning_css_class(SeverityLevel::Progressive), "warning");
        assert_eq!(warning_css_class(SeverityLevel::Preference), "warning");
    }

    #[test]
    fn default_params_have_no_verifiable_content() {
        assert!(!has_verifiable_content(&Parameters::default()));
    }
}
