use futures_util::Stream;

use crate::{Client, Error, types};

impl Client {
    /// Every audit entry of a workspace from the start, following the `next` cursor.
    pub fn audit_entries<'a>(
        &'a self,
        workspace: &'a str,
    ) -> impl Stream<Item = Result<types::EntryView, Error<types::Problem>>> + 'a {
        async_stream::try_stream! {
            let mut after = 0;
            loop {
                let page = self.audit_list().ws(workspace).after(after).send().await?.into_inner();
                for entry in page.items {
                    yield entry;
                }
                match page.next {
                    Some(next) => after = next,
                    None => break,
                }
            }
        }
    }
}
