; A fact with several matches goes match by match, the last one first. So the split that
; decided about a partial match sets its turn, also if a call rejected the ones before.
(deffunction same (?x ?y) (eq ?x ?y))
(defrule called
  (a ?x) (not (b $? ?y&:(same ?x ?y) $?)) => (printout t "called " ?x crlf))
(defrule compared
  (a ?x) (not (b $? ?x $?)) => (printout t "compared " ?x crlf))
(defrule other
  (a ?x) (not (b $? ?y&~?x $?)) => (printout t "other " ?x crlf))
