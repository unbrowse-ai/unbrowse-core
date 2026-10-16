import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@/components/quartz/ui/empty-state";
import { PageHeader, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";

export function NotBuilt({ title }: { title: string }) {
  return (
    <>
      <PageHeader>
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle>{title}</PageHeaderTitle>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>
      <Empty>
        <EmptyHeader>
          <EmptyTitle>Not built yet</EmptyTitle>
          <EmptyDescription>This area comes in a later slice.</EmptyDescription>
        </EmptyHeader>
      </Empty>
    </>
  );
}
