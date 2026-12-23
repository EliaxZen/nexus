//! A lista de pessoas na tela muda linha por linha: quem entra e quem sai pode ser animado, e quem fica não pisca.
use crate::Person;
use slint::{Model, SharedString, VecModel};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Quanto a linha de quem saiu ainda aparece. Um pouco mais que `Theme.normal`, em `theme.slint`.
const LEAVING: Duration = Duration::from_millis(250);

/// Junta à lista nova quem acabou de sair, marcado, até a animação terminar.
pub fn with_leaving(shown: &[Person], mut now: Vec<Person>, gone: &mut HashMap<SharedString, Instant>, at: Instant) -> Vec<Person> {
    gone.retain(|id, _| shown.iter().any(|p| p.id == *id) && !now.iter().any(|p| p.id == *id));
    for (i, p) in shown.iter().enumerate() {
        if !now.iter().any(|q| q.id == p.id) && at - *gone.entry(p.id.clone()).or_insert(at) < LEAVING {
            now.insert(i.min(now.len()), Person { leaving: true, speaking: false, ..p.clone() });
        }
    }
    now
}

/// Deixa o modelo igual a `v` mexendo só no que mudou.
pub fn sync(m: &VecModel<Person>, v: &[Person]) {
    for i in (0..m.row_count()).rev() {
        if m.row_data(i).is_some_and(|p| !v.iter().any(|q| q.id == p.id)) {
            m.remove(i);
        }
    }
    for (i, p) in v.iter().enumerate() {
        match m.row_data(i) {
            Some(old) if old == *p => {}
            Some(old) if old.id == p.id => m.set_row_data(i, p.clone()),
            _ => m.insert(i, p.clone()),
        }
    }
    // Alguém trocou de posição: não acontece com a ordem de hoje, mas uma linha repetida seria pior que piscar.
    if m.row_count() != v.len() {
        m.set_vec(v.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(ids: &[&str]) -> Vec<Person> {
        ids.iter().map(|i| Person { id: (*i).into(), ..Default::default() }).collect()
    }
    fn ids(v: &[Person]) -> Vec<&str> {
        v.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn quem_sai_fica_marcado_so_durante_a_animacao() {
        let (mut gone, t) = (HashMap::new(), Instant::now());
        let a = with_leaving(&people(&["", "a", "b"]), people(&["", "b"]), &mut gone, t);
        assert_eq!((ids(&a), a[1].leaving, a[2].leaving), (vec!["", "a", "b"], true, false));
        // Voltou antes do fim: deixa de estar saindo.
        let b = with_leaving(&a, people(&["", "a", "b"]), &mut gone, t + LEAVING / 2);
        assert!(gone.is_empty() && b.iter().all(|p| !p.leaving));
        let c = with_leaving(&b, people(&["", "b"]), &mut gone, t);
        assert_eq!(ids(&with_leaving(&c, people(&["", "b"]), &mut gone, t + LEAVING)), ["", "b"]);
    }

    #[test]
    fn a_lista_na_tela_acompanha_entradas_saidas_e_trocas() {
        let m = VecModel::from(vec![]);
        for want in [&["", "b"][..], &["", "a", "b", "c"], &["", "c"], &["", "c", "a"], &["a", "", "c"], &[]] {
            sync(&m, &people(want));
            assert_eq!(ids(&m.iter().collect::<Vec<_>>()), want);
        }
    }
}
