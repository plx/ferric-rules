; A pattern that tests only its own fields is the same with `:(and A B)` as with
; `:A&:B`, with `:(or A B)` as with `:A|:B`, and with an `and` that reads two fields.
(deffacts data (go 1) (go 2) (go 3) (item 1) (item 2) (pair 1 2) (pair 3 4) (l 0))
(defrule ands (go 1) (l ?x) (item ?v&:(> ?v 0)&:(< ?v 9)) => (printout t "ands " ?v crlf))
(defrule and (go 1) (l ?x) (item ?v&:(and (> ?v 0) (< ?v 9)))
  => (printout t "and " ?v crlf))
(defrule ors (go 2) (l ?x) (item ?v&:(> ?v 5)|:(< ?v 9)) => (printout t "ors " ?v crlf))
(defrule or (go 2) (l ?x) (item ?v&:(or (> ?v 5) (< ?v 9))) => (printout t "or " ?v crlf))
(defrule two-fields (go 3) (l ?x) (pair ?a ?b&:(and (> ?b 0) (> ?a 0)))
  => (printout t "two-fields " ?a crlf))
(defrule two-fields-apart (go 3) (l ?x) (pair ?a ?b&:(> ?b 0)&:(> ?a 0))
  => (printout t "two-fields-apart " ?a crlf))
