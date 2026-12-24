; `?a:` is a variable of its own and no slot of the member `?a`.
(deftemplate t (slot n))
(deffacts d (t (n 1)) (r 1 -1))
(defrule one (r ?a: ?b:&:(any-factp ((?a t)) (> ?a: 0))) => (printout t one crlf))
(defrule two (r ?a: ?b:&:(any-factp ((?b t)) (> ?b: 0))) => (printout t two crlf))
