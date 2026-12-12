use serde::{Deserialize, Serialize};

macro_rules! actions {
    ($($action:ident => ($label:literal, $immediate:literal)),+ $(,)?) => {
        /// Stable identifiers for configurable HANDY toolbar commands.
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum ActionId { $($action),+ }

        impl ActionId {
            pub(crate) const ALL: &'static [Self] = &[$(Self::$action),+];

            pub(crate) const fn label(self) -> &'static str {
                match self { $(Self::$action => $label),+ }
            }

            pub(crate) const fn may_take_effect_immediately(self) -> bool {
                match self { $(Self::$action => $immediate),+ }
            }
        }
    };
}

actions! {
    CloseDocument => ("문서 닫기", true),
    Draft => ("기안하기", true),
    DocumentInformation => ("문서정보·결재선·수신자 지정", false),
    AssignReaders => ("공람자 지정", true),
    PreviousDocument => ("이전 문서 보기", true),
    NextDocument => ("다음 문서 보기", true),
    OriginalDraftSummary => ("원기안문 요지", true),
    EditSummary => ("요지 작성·조회", true),
    EditOpinion => ("의견 작성·조회", true),
    ViewHistory => ("이력정보 확인", true),
    CreateAttachment => ("첨부파일 작성", true),
    AddRelatedInformation => ("관련정보 추가", true),
    CopyBody => ("본문 복사", true),
    SaveToPc => ("PC에 저장", true),
    SaveAs => ("새 이름으로 저장", true),
    SaveToDrafts => ("임시저장함에 저장", true),
    Print => ("인쇄", true),
    Recall => ("회수", true),
    AuditOpinion => ("감사 의견서", true),
    Approve => ("승인", true),
    Receive => ("접수", true),
    Reject => ("반려", true),
    CompleteApproval => ("결재", true),
}

impl ActionId {
    pub(crate) const fn alternate_label(self) -> Option<&'static str> {
        match self {
            Self::DocumentInformation => Some("결재정보"),
            _ => None,
        }
    }
}
