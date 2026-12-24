; Alternatives are tried from left to right, so no test after a match runs.
(defrule plain (item ?x&b|:(> ?x 0)) => (printout t "plain " ?x crlf))
(defrule joined (k ?k) (item ?x&b|:(> ?x ?k)) => (printout t "joined " ?x crlf))
(defrule negated (k ?) (item ?x&~b&:(> ?x 0)) => (printout t "negated " ?x crlf))
(deffacts d (k 0) (item b) (item 5))
