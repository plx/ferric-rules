; A partial match that finds another fact goes to the end of the list of that fact.
(deftemplate item (slot key) (slot value))
(defrule none
  (a ?x) (not (b ?)) => (printout t "none " ?x crlf))
(defrule other
  (c ?x) (not (b ?)) => (printout t "other " ?x crlf))
(defrule absent
  (k ?x) (not (item (key ?x))) => (printout t "absent " ?x crlf))
(defrule low
  (k ?x) (not (item (value ?v&:(> ?v ?x)))) => (printout t "low " ?x crlf))
(defrule high
  (k ?x) (exists (item (value ?v&:(> ?v ?x)))) => (printout t "high " ?x crlf))
