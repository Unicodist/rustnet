//! `ValidateOnBuild`: static checks over the registrations' declared dependencies.

use crate::ServiceProviderOptions;
use crate::provider::Root;
use rustnet_extensions_dependency_injection_abstractions::{
    Dependency, DependencyKind, IServiceScopeFactory, ServiceCollection, ServiceIdentifier, ServiceImplementation,
    ServiceLifetime, ServiceType,
};
use rustnet_system::{Exception, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Unvisited,
    InProgress,
    Done,
}

struct Validator<'a> {
    services: &'a ServiceCollection,
    root: &'a Root,
    options: ServiceProviderOptions,
    marks: Vec<Mark>,
    errors: Vec<String>,
}

impl Validator<'_> {
    fn dependencies(&self, reg: usize) -> &[Dependency] {
        match self.services.descriptors()[reg].implementation() {
            ServiceImplementation::Type { dependencies, .. } => dependencies,
            _ => &[],
        }
    }

    fn implementation_name(&self, reg: usize) -> String {
        match self.services.descriptors()[reg].implementation_type() {
            Some(t) => t.name().to_owned(),
            None => self.root.registrations[reg].id.to_string(),
        }
    }

    fn targets(&self, dep: &Dependency) -> Vec<usize> {
        let regs = self.root.lookup(&dep.id);
        match dep.kind {
            DependencyKind::All => regs.to_vec(),
            DependencyKind::Required | DependencyKind::Optional => regs.last().copied().into_iter().collect(),
        }
    }

    fn is_builtin(id: &ServiceIdentifier) -> bool {
        id.key.is_none() && id.service_type == ServiceType::of::<dyn IServiceScopeFactory>()
    }

    /// Depth-first walk from `reg`. `stack` is the current path, used to report
    /// cycles; `owner` is the singleton at the root of a captive chain.
    fn visit(&mut self, reg: usize, stack: &mut Vec<usize>, owner: Option<usize>) {
        let lifetime = self.root.registrations[reg].lifetime;
        if self.options.validate_scopes && lifetime == ServiceLifetime::Scoped {
            if let Some(owner) = owner {
                self.errors.push(format!(
                    "Cannot consume scoped service '{}' from singleton '{}'.",
                    self.root.registrations[reg].id, self.root.registrations[owner].id
                ));
                return;
            }
        }
        if self.marks[reg] == Mark::InProgress {
            let start = stack.iter().position(|&r| r == reg).unwrap_or(0);
            let chain: Vec<String> = stack[start..]
                .iter()
                .chain(std::iter::once(&reg))
                .map(|&r| self.root.registrations[r].id.to_string())
                .collect();
            self.errors.push(format!(
                "A circular dependency was detected for the service of type '{}'.\n{}",
                self.root.registrations[reg].id,
                chain.join(" -> ")
            ));
            return;
        }
        // A finished node needs revisiting only to find captive scoped services below a singleton.
        if self.marks[reg] == Mark::Done && !(self.options.validate_scopes && owner.is_some()) {
            return;
        }
        let owner = if lifetime == ServiceLifetime::Singleton { Some(reg) } else { owner };
        self.marks[reg] = Mark::InProgress;
        stack.push(reg);
        for dep in self.dependencies(reg).to_vec() {
            let targets = self.targets(&dep);
            if targets.is_empty() {
                if dep.kind == DependencyKind::Required && !Self::is_builtin(&dep.id) {
                    self.errors.push(format!(
                        "Unable to resolve service for type '{}' while attempting to activate '{}'.",
                        dep.id,
                        self.implementation_name(reg)
                    ));
                }
                continue;
            }
            for target in targets {
                self.visit(target, stack, owner);
            }
        }
        stack.pop();
        self.marks[reg] = Mark::Done;
    }
}

pub(crate) fn validate(services: &ServiceCollection, root: &Root, options: ServiceProviderOptions) -> Result<()> {
    let count = services.count();
    let mut v = Validator { services, root, options, marks: vec![Mark::Unvisited; count], errors: Vec::new() };
    for reg in 0..count {
        let owner = (root.registrations[reg].lifetime == ServiceLifetime::Singleton).then_some(reg);
        if v.marks[reg] == Mark::Unvisited || owner.is_some() {
            v.visit(reg, &mut Vec::new(), None);
        }
    }
    let mut seen = std::collections::HashSet::new();
    v.errors.retain(|e| seen.insert(e.clone()));
    if v.errors.is_empty() {
        return Ok(());
    }
    let details: Vec<String> = v.errors.iter().map(|e| format!("({e})")).collect();
    let first = Exception::invalid_operation(v.errors[0].clone());
    Err(Exception::custom(
        "System.AggregateException",
        format!("Some services are not able to be constructed {}", details.join(" ")),
    )
    .with_inner(first))
}
