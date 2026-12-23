(defrule other (two ?n ?t ?id) => (printout t "two " ?id crlf))
(defrule tst (two ?n&1|20|3 zz ?id) (test (> ?n 10)) => (printout t "tst " ?id crlf))
(deffacts f (two 20 zz k1))
