//! `ValidateOnBuild`: static checks over the registrations' declared
//! dependencies. Every check is linear in registrations plus dependencies.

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
    errors: Vec<String>,
}

impl Validator<'_> {
    fn dependencies(&self, reg: usize) -> &[Dependency] {
        match self.services.descriptors()[reg].implementation() {
            ServiceImplementation::Type { dependencies, .. } => dependencies,
            _ => &[],
        }
    }

    fn lifetime(&self, reg: usize) -> ServiceLifetime {
        self.root.registrations[reg].lifetime
    }

    fn name(&self, reg: usize) -> String {
        self.root.registrations[reg].id.to_string()
    }

    fn implementation_name(&self, reg: usize) -> String {
        match self.services.descriptors()[reg].implementation_type() {
            Some(t) => t.name().to_owned(),
            None => self.name(reg),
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

    /// Missing required dependencies, for every registration.
    fn check_missing(&mut self) {
        for reg in 0..self.services.count() {
            for dep in self.dependencies(reg).to_vec() {
                if dep.kind == DependencyKind::Required && self.targets(&dep).is_empty() && !Self::is_builtin(&dep.id) {
                    self.errors.push(format!(
                        "Unable to resolve service for type '{}' while attempting to activate '{}'.",
                        dep.id,
                        self.implementation_name(reg)
                    ));
                }
            }
        }
    }

    /// Cycles, with a depth-first search that visits each registration once.
    fn check_cycles(&mut self) {
        let count = self.services.count();
        let mut marks = vec![Mark::Unvisited; count];
        let mut stack = Vec::new();
        for start in 0..count {
            if marks[start] == Mark::Unvisited {
                self.cycle_dfs(start, &mut marks, &mut stack);
            }
        }
    }

    fn cycle_dfs(&mut self, reg: usize, marks: &mut [Mark], stack: &mut Vec<usize>) {
        marks[reg] = Mark::InProgress;
        stack.push(reg);
        for dep in self.dependencies(reg).to_vec() {
            for target in self.targets(&dep) {
                match marks[target] {
                    Mark::Unvisited => self.cycle_dfs(target, marks, stack),
                    Mark::InProgress => {
                        let start = stack.iter().position(|&r| r == target).unwrap_or(0);
                        let chain: Vec<String> =
                            stack[start..].iter().chain(std::iter::once(&target)).map(|&r| self.name(r)).collect();
                        self.errors.push(format!(
                            "A circular dependency was detected for the service of type '{}'.\n{}",
                            self.name(target),
                            chain.join(" -> ")
                        ));
                    }
                    Mark::Done => {}
                }
            }
        }
        stack.pop();
        marks[reg] = Mark::Done;
    }

    /// Captive dependencies: a singleton that reaches a scoped service without
    /// passing through another singleton (each singleton is checked as its own root).
    fn check_captive(&mut self) {
        let count = self.services.count();
        // For each transient registration: the first scoped service it reaches, memoised.
        let mut memo: Vec<Option<Option<usize>>> = vec![None; count];
        let mut in_progress = vec![false; count];
        let singletons: Vec<usize> = (0..count).filter(|&r| self.lifetime(r) == ServiceLifetime::Singleton).collect();
        for singleton in singletons {
            for dep in self.dependencies(singleton).to_vec() {
                for target in self.targets(&dep) {
                    if let Some(scoped) = self.reaches_scoped(target, &mut memo, &mut in_progress) {
                        self.errors.push(format!(
                            "Cannot consume scoped service '{}' from singleton '{}'.",
                            self.name(scoped),
                            self.name(singleton)
                        ));
                    }
                }
            }
        }
    }

    fn reaches_scoped(
        &self,
        reg: usize,
        memo: &mut [Option<Option<usize>>],
        in_progress: &mut [bool],
    ) -> Option<usize> {
        match self.lifetime(reg) {
            ServiceLifetime::Scoped => return Some(reg),
            ServiceLifetime::Singleton => return None,
            ServiceLifetime::Transient => {}
        }
        if let Some(known) = memo[reg] {
            return known;
        }
        if in_progress[reg] {
            return None; // a cycle, reported by check_cycles
        }
        in_progress[reg] = true;
        let mut found = None;
        'deps: for dep in self.dependencies(reg) {
            for target in self.targets(dep) {
                if let Some(scoped) = self.reaches_scoped(target, memo, in_progress) {
                    found = Some(scoped);
                    break 'deps;
                }
            }
        }
        in_progress[reg] = false;
        memo[reg] = Some(found);
        found
    }
}

pub(crate) fn validate(services: &ServiceCollection, root: &Root, options: ServiceProviderOptions) -> Result<()> {
    let mut v = Validator { services, root, errors: Vec::new() };
    v.check_missing();
    v.check_cycles();
    if options.validate_scopes {
        v.check_captive();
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
