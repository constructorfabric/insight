use super::{CustomError, Surfaces, creating};
use crate::v3::domain::access::Owner;
use crate::v3::domain::definition::{Change, DefinitionId, DefinitionKind, DefinitionLabel};

impl Surfaces<'_> {
    pub(crate) async fn duplicate(
        &self,
        from: &DefinitionId,
        name: &DefinitionLabel,
    ) -> Result<DefinitionId, CustomError> {
        self.changeable(from).await?;
        let body = self.get(DefinitionKind::Dashboard, from).await?;
        let to = DefinitionId::generate();

        let mut changes = creating(
            DefinitionKind::Dashboard,
            &to,
            name,
            body,
            self.caller.person,
        );
        changes.push(Change::CarryEntries {
            from: from.clone(),
            to: to.clone(),
            placer: self.caller,
        });
        changes.push(Change::CarryTags {
            from: from.clone(),
            to: to.clone(),
            scope: Owner::Person(self.caller.person),
        });

        self.definitions
            .apply(&changes)
            .await
            .map_err(CustomError::Store)?;

        Ok(to)
    }
}
